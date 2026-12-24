# Backups

> [!IMPORTANT]
> **Whoever has a backup should run a program from after 2026-12-23, 09:45 UTC.** Older ones could stop sending to a bucket without a word, and after `renumber` on an older copy of the data the backup could be useless, though the state was `well` ([more](#going-back-on-purpose)). A newer one says so if it finds that. Update, and then look at `/operator/backup` once.

The server can copy all that it keeps to a folder or to an S3-compatible bucket while it runs, a second behind, and `diamondback restore` makes a data folder from that again. [crates/backup/DESIGN.md](../crates/backup/DESIGN.md) says how it works and why it is right.

**Has something happened, and you need it all back now? Go to [At three in the morning](#at-three-in-the-morning).** It is the only part that you have to read.

**There is no backup unless you turn it on**, and the server says so at each start.

- [At three in the morning](#at-three-in-the-morning)
- [Setting it up](#setting-it-up): by hand, [with `docker/`](DOCKER.md#backups), or [with `deploy/`](#with-deploy)
- [What you lose, and what you don't](#what-you-lose-and-what-you-dont)
- [Watching it](#watching-it), and what to do [when the server can't read its own files](#when-the-server-cant-read-its-own-files) or [an account isn't whole](#an-account-that-isnt-whole)
- [A drill](#a-drill)
- [After a restore](#after-a-restore)
- [Going back on purpose](#going-back-on-purpose)
- [If somebody breaks into the server](#if-somebody-breaks-into-the-server)
- [What it costs](#what-it-costs)

## At three in the morning

**What you need is one file:** the emergency sheet that you made when you set this up, `emergency.env` or, with `deploy/`, the copy of the secrets. If you don't have it, look for it first: nothing below works without the key that is in it.

**First make sure that the old server is over.** If its machine still runs, stop the server there. If its disk is still good, there is nothing to restore: start it again. If you don't know whether the disk is good, take it out and keep it. **It must never start again with its old data** once the restored one has begun.

### Without `deploy/`

On any Linux machine, with the program and the egress proxy of this repository ([README](../README.md#getting-started), steps 1 and 2). Below, `diamondback` is that program and `egress` that proxy, each with its path in front. All of it is for bash, in a folder that has `emergency.env`.

**1.** Read the sheet, and start the proxy. Leave it running:

```bash
. ./emergency.env
env -i EGRESS_STORAGE_URL="$DIAMONDBACK_BACKUP_BUCKET" "$(type -P egress)" -listen "$DIAMONDBACK_EGRESS" &
```

(`env -i`: the proxy talks to everybody, and must not get to know the secrets of the sheet.)

**2.** Get the data back. The folder mustn't be there yet:

```bash
diamondback restore "$DIAMONDBACK_DATA"
```

It takes about ten seconds for a gigabyte. **The last line says whether all is there**, and so does the exit status: 0 if it is, 2 if a secret is another one, 3 if the old server still runs, 4 if something isn't: some accounts, some pictures or videos, what was damaged before it was backed up, the newest moment, or with `--before` something that may be from before the moment that was asked for. **With 4 the data are there all the same, and a server can be started with them**: the last line says what they lack, and how much of it. (Programs from before 2026-12-24 say nothing of pictures and of what was damaged in the last line, and end with 0. There look for `LACKS THE BLOB` and `DAMAGED ALREADY`.) The lines to look for:

| It says | |
|---|---|
| `.. IS THERE, as pds.example.com was at ..` | **the data are back**, and it says as of when |
| `the old server gave a sign 40 seconds ago ..` | it waits, for three minutes at the most, to be sure that the old one has ended. Let it |
| `THE OLD SERVER STILL RUNS` | it does. Find it and stop it. Then remove the new folder, and begin again with step 2. If it has ended for sure, somebody else writes to your bucket: `diamondback restore --no-wait` |
| **`THESE DATA ARE THERE, BUT NOT THE NEWEST ..`**, in the last line | a part of the backup is gone or damaged, and the line says up to when the old server had sent it. Or the bucket was away for so long that the server had to go on without it, and then this comes from before that. If the bucket keeps versions, look there first: [below](#if-somebody-breaks-into-the-server) |
| **`.. the state at .. was wanted ..`**, in such a last line after `--before` | a part of the log from before that moment is gone, or may be, as nobody knows of when something is that isn't there. The line says from when the data are. With an earlier moment, from in front of what is gone, the status is 0 |
| **`ALL IS THERE BUT FOR 2 ACCOUNTS ..`**, in the last line | these accounts are off, and the lines before name them. Everybody else goes on: [An account that isn't whole](#an-account-that-isnt-whole) can wait until the morning. If they are many, look at the lines above that one before you start the server: they say when everybody was whole, and how much everybody would lose by going back to that moment |
| **`THE POSTS ARE ALL THERE, 3 PICTURES OR VIDEOS ARE NOT ..`**, in the last line | go on. The lines `THE BACKUP LACKS THE BLOB ..` name them, and whose they are. Mostly they are from the last seconds, or the old server had lost them itself. Whoever uploads one again brings it back |
| **`NOT ALL IS AS IT WAS WRITTEN: ..`**, in the last line | go on. The old server's disk had spoilt something before it was backed up, and the lines `DAMAGED ALREADY WHEN IT WAS BACKED UP` say in which files. What was in those places is gone, unless an earlier moment still has it |
| **`.. the other backup of this server, .., speaks of a log up to ..`**, in the last line | the bucket and the folder don't agree, and the one that had come further has lost something. This is the newest state that either of them can give. If the other one's bucket keeps versions, look there first |
| `THE ROTATION KEY ISN'T THE ONE THAT ..` | your sheet is an old one. Look for the right one before you go on: without that key no account can ever move away |
| `THIS POINT CAN'T BE RESTORED: ..` | something is missing in the backup. It takes the newest moment that is whole, by itself |
| `DAMAGED IN THE BACKUP: ..` | that object isn't as it was written. It goes on without it |
| `.. start it again with the same words ..` | the bucket doesn't answer, or this disk is full. Step 2 once more goes on where it was |

**3.** Start the server, as you always did. Do it now, and with the same sheet:

```bash
diamondback
```

At this first start it looks at the backup once more, and says where the firehose goes on. If it ends instead, it says why:

| It says | |
|---|---|
| `AND THE BACKUP HAS MORE THAN THEY DO` | the old server went on after step 2, or this folder is from another day. Move it away, and begin again with step 2 |
| `the old server gave a sign 40 seconds ago ..` | it waits for the same reason, three minutes at the most |
| `the server that they are from is still running` | stop it. Then begin again with step 2 |
| `That can't be found out: ..` | the bucket doesn't answer. Start it again when it does. If there is no bucket any more, and only then: `diamondback renumber --without-looking "$DIAMONDBACK_DATA"`, and start it again |
| `this machine's clock says ..` | set the clock, and start it again |

**4.** Look at it from another terminal:

```bash
. ./emergency.env
curl http://127.0.0.1:2583/xrpc/_health
curl -K <(printf 'user = "admin:%s"\n' "$DIAMONDBACK_ADMIN_PASSWORD") ${DIAMONDBACK_CLIENT_HEADER:+-H "$DIAMONDBACK_CLIENT_HEADER: 127.0.0.1"} http://127.0.0.1:2583/operator/backup
```

The last one has to say `"state":"well"` after a minute or so: the restored server has a backup again. Then lead the visitors to this machine, by the tunnel, the proxy in front or the DNS record. That's all for tonight. [After a restore](#after-a-restore) can wait until the morning.

### With `deploy/`, and a name of your own

On the new machine, in a checkout of this repository. `SHEET` is the copy of the secrets:

```bash
export DIAMONDBACK_STATE=~/diamondback-state
mkdir -p $DIAMONDBACK_STATE && cp deploy/settings.example $DIAMONDBACK_STATE/settings
# Now edit that file: HOSTNAME_PUBLIC, HANDLES, TUNNEL_ID and TUNNEL_CREDENTIALS as they were, and CPU_LIST and the DISK_ and DATA_ limits so that they fit this machine
deploy/build                                 # some minutes
deploy/backup-secrets --restore SHEET        # the secrets, and where the backup is
deploy/restore                               # the table above says what its lines mean
deploy/start                                 # it runs, and only this machine can reach it
deploy/backup state                          # has to say "well", after a minute or so
deploy/tunnel-up                             # and now everybody can
```

### With `docker/`

The image, `compose.yaml`, `.env` and the four keys, and a `DATA_FOLDER` that is empty. Then, in the folder with `compose.yaml` ([DOCKER.md](DOCKER.md#a-restore)):

```bash
docker compose run --rm do restore           # the table above says what its lines mean, the last one whether all is there, and so does the status
docker compose up -d                         # everybody can reach it now
docker exec diamondback pds state            # has to say "ok  backup" after a minute or so
```

### When the whole machine is gone

and with it the server's name, as with a quick tunnel (`deploy/quick`). The accounts go on under another name.

```bash
export DIAMONDBACK_STATE=~/diamondback-state
mkdir -p $DIAMONDBACK_STATE && cp deploy/settings.example $DIAMONDBACK_STATE/settings
# Now edit that file: CPU_LIST and the DISK_ and DATA_ limits have to fit this machine
deploy/build                                                  # some minutes
deploy/quick open --restore SHEET --untested                  # it says its new name at the end
$(deploy/quick env) deploy/backup state                       # has to say "well", after a minute or so
```

The server is back, with all accounts, and knows the name that it had. But the accounts' DIDs still say the old one, so nobody else finds them yet. These steps change that. **Each DID gets an entry in the PLC directory, which stays there for good:**

```bash
deploy/quick plc --write SHEET                                                         # from here on it may write to the directory
deploy/quick connect NETWORK                                                           # a file with the lines APPVIEW= and CRAWLERS=, as before. Now, as the relay has to hear of each change
$(deploy/quick env) deploy/ask --admin POST /operator/identities '{}'                  # looks what is to be done, and sends nothing
$(deploy/quick env) deploy/ask --admin GET /operator/identities                        # again, until "state" is "over". Nearly all should be "would change"
$(deploy/quick env) deploy/ask --admin POST /operator/identities '{"send":true}'       # does it
```

`plc --write` and `connect` want a build that has passed its checks with others around it, as they did the first time: `deploy/check-connected --only writes`, and `--only joins`, a quarter of an hour each. 20 accounts in an hour can follow, by default. The account of `deploy/first-account` can't: its DID was at a tunnel of its own, and that name is gone for good. [PUBLIC.md](PUBLIC.md), section 11, "The same accounts at another address", says how to make that more, and what else the answers can say.

## Setting it up

You need a bucket, or a folder on another disk, and better on another machine.

**First, for a bucket: turn on versions, and make a key that can't delete.** Whoever breaks into the server has its key for the bucket. With a key that may delete, or in a bucket that keeps no versions, they can destroy the backup along with the server, and nothing here can prevent it. So:

- turn on **versioning** for the bucket, and if there is **object lock**, a retention of some weeks;
- give the server a key that may write, read and list, but not delete, with `BACKUP_DELETES=false`, and clean up from another machine with another key. [If somebody breaks into the server](#if-somebody-breaks-into-the-server) has such a policy, what it costs, and how to get at the versions.

A folder has neither, and whoever breaks into the server can write to it. So a folder alone is for a disk that dies, and not for a thief.

**1. Make a key**, beside the other secrets of the server (as in the [README](../README.md#getting-started), step 3):

```bash
cd ~/diamondback
umask 077
openssl rand -hex 32 > backup-key
```

**2. Say where it goes.** A bucket, by its URL. Its name may stand in the path or in the host. The secret key that belongs to `ACCESS_KEY` is in the file `bucket-secret`:

```bash
export DIAMONDBACK_BACKUP_BUCKET=https://s3.eu-central-1.amazonaws.com/my-bucket
export DIAMONDBACK_BACKUP_REGION=eu-central-1
export DIAMONDBACK_BACKUP_ACCESS_KEY=the-id-of-its-key
export DIAMONDBACK_BACKUP_SECRET_KEY_FILE=$PWD/bucket-secret
export DIAMONDBACK_BACKUP_KEY_FILE=$PWD/backup-key
```

Or a folder. It has to be there, as an empty one below a disk that isn't mounted would be filled otherwise:

```bash
export DIAMONDBACK_BACKUP_FOLDER=/mnt/backup/diamondback
export DIAMONDBACK_BACKUP_KEY_FILE=$PWD/backup-key
```

With both set there are two backups, and neither waits for the other. A restore takes the one from which the newest state can be made. If the other one speaks of something newer still, which can't be made from it, the last line says so, with status 4.

**3. Make the emergency sheet**, with bash, in the terminal in which all of the server's settings are exported. It has every setting and every secret in one file:

```bash
umask 077
for name in $(compgen -e DIAMONDBACK_); do
  case $name in
    *_FILE) printf 'export %s=%q\n' "${name%_FILE}" "$(cat "${!name}")" ;;
    *) printf 'export %s=%q\n' "$name" "${!name}" ;;
  esac
done > emergency.env
```

**Copy `emergency.env` to a place that has nothing to do with this machine or with the bucket**, such as a password manager, and print it. Then remove it here. **Whoever has it and the bucket has everything:** password hashes, sessions, the signing keys of all accounts, private preferences, mail addresses. **And without it the backup is noise, for you too:**

| | If it is lost |
|---|---|
| `BACKUP_KEY` | **the backup is gone** |
| `ROTATION_KEY` | **the DIDs of all accounts that were made here can never be moved or changed again** |
| `SESSION_SECRET` | everybody has to sign in again, and all app passwords end |
| `ADMIN_PASSWORD` | you take another one |

Make a new sheet whenever one of the settings changes.

**4. Start the server.** It says at which position the backup begins, and then, after seconds or hours, `THE BACKUP IS WHOLE`. **Until then there is nothing to restore.** From there on it is a second behind.

**5. Do a [drill](#a-drill)**, now. And have [something ring](#watching-it) when it fails.

| Setting | Default | |
|---|---|---|
| `BACKUP_FOLDER`, `BACKUP_BUCKET` | | where it goes. Without either there is no backup |
| `BACKUP_KEY` | | 64 hex digits, or a file with `BACKUP_KEY_FILE` |
| `BACKUP_PREFIX` | | in front of all names in the bucket. **Each server needs one of its own** |
| `BACKUP_REGION` | `us-east-1` | `auto` for some, `garage` for Garage |
| `BACKUP_ACCESS_KEY`, `BACKUP_SECRET_KEY` | | the second one also from a file |
| `BACKUP_EVERY` | 1, or 10 with `BACKUP_DELETES=false` | seconds between two pieces of the log. With more there are fewer requests, and more is at risk |
| `BACKUP_KEEP` | 14 | days for which each moment can be gone back to |
| `BACKUP_DELETES` | `true` | whether the server removes old objects, see [below](#if-somebody-breaks-into-the-server) |
| `BACKUP_RATE` | no limit | bytes a second for files and blobs. The log doesn't wait |
| `BACKUP_LET_GO` | | numbers of accounts that can't be read as a whole and may stay so, with commas between them ([when](#when-the-server-cant-read-its-own-files)) |
| `BACKUP_ANNOUNCE` | 15000 | events a day that tell the network of accounts after a restore, two for each ([how long that takes](#after-a-restore)) |

**Which buckets.** It was tried with MinIO, Garage, SeaweedFS, versitygw and RustFS. Amazon's own S3 is what all of these copy, but nobody has tried it. A bucket needs signatures of version 4, lists of version 2, and lists that have what was written a moment ago. Of an object that isn't there it says 404 with the code `NoSuchKey`, as all of these do. With another code the server asks for a list too, and a 404 that isn't from the bucket at all, as from a proxy while the bucket starts, only means that it is tried again.

**A bucket at home.** All requests go through the egress proxy, and that refuses private addresses and plain HTTP. To let the backups through, and nothing else, tell it the bucket whenever it starts: `EGRESS_STORAGE_URL=$DIAMONDBACK_BACKUP_BUCKET` in its environment.

**Never give the bucket a rule that removes what is old.** A picture is sent once and needed for as long as its post is there. The server removes what isn't needed any more, by itself.

### With `docker/`

`setup` has made the key already. The bucket or the folder goes into `.env`: [DOCKER.md](DOCKER.md#backups).

### With `deploy/`

The server has to be there already. For a quick tunnel's instance, write `$(deploy/quick env)` in front of each command that isn't `deploy/quick`, and take `deploy/quick mend` for the fourth step.

1. In the settings (`$DIAMONDBACK_STATE/settings`, and for a quick tunnel's instance the file of that name in its own folder, `$DIAMONDBACK_STATE/diamondback-quick`): `BACKUP_BUCKET`, `BACKUP_REGION` and `BACKUP_ACCESS_KEY`, or `BACKUP_FOLDER`. `deploy/settings.example` says what each has to look like. The other settings above go into `SERVER_ENV`.
2. `deploy/backup key` makes the key, and asks for the secret key of the bucket. Both get to where the other secrets are.
3. `deploy/backup-secrets SHEET` writes the emergency sheet: all secrets, and where the backup is. **Copy it to another place than this machine.**
4. `deploy/stop`, and `deploy/start --public`.
5. `deploy/backup state` says how it is, and ends with 1 if it needs somebody. So a timer can ring by it. `deploy/quick state` has the same line.

The egress proxy then lets the backups go to that one bucket, and nothing else that anybody asks the server for. If the bucket is at an address of its own, such as `http://192.168.1.20:9000/my-bucket`, the firewall around the proxy opens for that address and that port, and for no other.

A `BACKUP_FOLDER` belongs to the container's user, and nobody else can read it. If its disk comes into another machine, that user may have another number there. `deploy/restore` then can't read it, and `sudo chown -R` with the owner of `docker volume inspect -f '{{.Mountpoint}}' NAME-data` puts that right.

## What you lose, and what you don't

| What happens | What is lost |
|---|---|
| The server is killed, or its machine loses power | nothing. That is the store's own business, and needs no backup |
| The disk is gone | what was written in the last second or two. `GET /operator/backup` says how long it is at each moment |
| The disk has a bad spot, or a file has gone | nothing, if you do [something about it](#when-the-server-cant-read-its-own-files) on the same day. Later, what the account with that file has written since |
| The disk is gone, and the bucket couldn't be reached before | what was written since then. The server says so loudly from the fifth minute on |
| Somebody has deleted something by mistake | nothing, for the days that you keep (`BACKUP_KEEP`): you can go back to any moment of these |
| The key of the backup is gone | **the backup** |
| The rotation key is gone | **the DIDs of all accounts that were made here** |

A video that was uploaded in the last seconds may lack in the backup while the post about it is there. And a picture that somebody took away again within a second or two never gets there, so a moment from in between lacks it. A restore names such blobs, and ends with 4.

## Watching it

```bash
curl -K <(printf 'user = "admin:%s"\n' "$(cat admin-password)") http://127.0.0.1:2583/operator/backup
```

With a `CLIENT_HEADER` in the settings it wants that too: `-H "X-Forwarded-For: 127.0.0.1"`, for example.

```json
{"backups": [{"to": "https://s3.eu-central-1.amazonaws.com/my-bucket/", "life": 1, "state": "well", "safeAt": "2026-12-22T04:46:12.518Z", "secondsAtRisk": 1, "bytesAtRisk": 0, "comparedAt": "2026-12-21T22:10:05Z", ..}], "restored": null}
```

| `state` | |
|---|---|
| `well` | what was on this disk five minutes ago, or later, is in the backup |
| `first backup` | it is being made. Nothing can be restored yet. After a gap in the log (`behind`) it is made anew, and what was there before that can still be restored |
| `starting` | the server has just started, and doesn't know yet whether this backup is its own. `why` says what it waits for. It serves meanwhile |
| `comparing` | the server has just started, and looks through the bucket. What was there before still is, but nobody has looked yet whether all of it is. Or a part of the log had gone from there and is sent again |
| `damaged` | **this server can't read some of its own files any more, and the backup has them.** `damages` names them. Bring them back today: [below](#when-the-server-cant-read-its-own-files) |
| `lacking` | **this server can't read some of its own files, and the backup never had them.** `lacks` names them. All else is as with `well` |
| `strangers` | all is well, but **somebody else has put objects there**, and `strangers` names some. Nothing goes by them. Unless you know whose they are, the key of the bucket is no secret any more: [below](#if-somebody-breaks-into-the-server) |
| `failing` | the last request failed, and `trouble` says how. It is tried again and again, and `secondsAtRisk` goes on counting |
| `behind` | it works, but it doesn't keep up. `safeAt` says up to when all is there. **After 25 hours the server lets go of what it hasn't sent**, as its disk would fill up, and the log says `THE LOG HAS LOST WHAT WASN'T SENT IN TIME`. All moments from before that can still be restored, and there is no new one before the server has caught up |
| `refused` | **nothing is backed up any more**, and `why` says what to do. It never goes on by itself |

`waitsForAccount` names an account that brings a large repository whose files are still on their way. What others write doesn't wait for them, but `safeAt` stays in front of that import until they are there. **An import that was answered is as safe as a post**: it is on this disk then, and in the backup once `safeAt` says so. For a large one that takes minutes and not a second. If the machine is lost before, that account is [off after the restore](#an-account-that-isnt-whole) and has to be imported again, and nobody else has lost
anything by it.

**Once a day the server looks whether all of its log is there** that its own disk still has, and sends again what somebody has removed or a disk has spoilt.

### When the server can't read its own files

A disk gets bad spots, somebody takes a right away, or a folder goes by mistake. That is what a backup is for, so **nothing goes from it that the server can't read any more**, however long that takes. Everybody else goes on as before. The log has a line in capitals when it happens, and once a day after that, with the number of the account, what can't be read, and
the command that helps. `GET /operator/backup` and `check-backup` say the same, and `check-backup` ends with 1.

**`SOMETHING OF ACCOUNT 7 CAN'T BE READ HERE ANY MORE. THE BACKUP HAS ALL OF IT`** (`damaged`): if it is a matter of rights, put them right, and that is all. Otherwise stop the server **on the same day**, bring it back, and start it again:

```bash
diamondback refetch "$DIAMONDBACK_DATA" 7        # as the user who the server runs as. With deploy/: deploy/stop, deploy/backup refetch 7, deploy/start
```

It compares all files of that account with their sums, and brings those that aren't right. Nothing else changes, and nothing is lost. Without a number it reads everything that the server has, and so finds what nobody has noticed yet. That takes as long as your disk needs for it. **If the disk is failing, don't mend what is on it**: restore the whole backup onto another one.

With two backups this may also follow a restore: the one that it was made from lacked a picture of the last moment, and the other one has it. `refetch` asks both.

**`ACCOUNT 7 HAS LOST SOMETHING HERE. THE BACKUP HAS IT AS IT WAS AT ..`** (`damaged`): nobody did that for a day or two, and the store has gone on without what it couldn't read. [An account that isn't whole](#an-account-that-isnt-whole) says how to get it back.

**`CAN'T READ .., SO THE BACKUP LACKS IT`** (`lacking`): it was never in the backup, as when the disk was bad before that began. All else is there.

- **A blob**: the picture or video is lost, unless you have an older copy of the data folder. Put the file back as `blobs/NUMBER/CID`, or have its owner upload it once more.
- **One of an account's files**, `accounts/..`: a part of the account is lost, unless the backup has an earlier moment. [An account that isn't whole](#an-account-that-isnt-whole) goes for it too.
- **A checkpoint**: nothing is lost. The backup takes the one before.

It is tried again each minute, and gets there by itself once it can be read.

**As long as an account can't be read, no old object goes**, neither by itself nor with `clean-backup`, but for those that nobody needed even before that. So the backup grows. If an account may stay as it is, say so by its number, and start the server again: `BACKUP_LET_GO=7`. From then on old things of that account go like all others, nobody is told of it any more, and after `BACKUP_KEEP` days there is
no way back to what it had. Take the number out of the settings once the account is gone or whole again.

### An account that isn't whole

A disk has lost something of an account and nobody brought it back in time, or the machine was lost while the account's files were on their way. After a restore such an account is **off**: nobody can read it or sign in, others aren't told of it, and all its sessions and app passwords have ended. The last lines of the restore, the log at each start and
`"notWhole"` in `GET /operator/backup` name it, with the moment at which it was whole. The backup keeps that moment, however old it gets, as long as the account isn't whole.

**If these are many, and the restored server hasn't started yet**, there is another way. The restore says `AT .. EVERYBODY WAS WHOLE`, how long before the newest moment that was, and the command that brings that moment. It costs everybody what they have written since, and it saves you all that follows here. With one or two accounts, or once the server runs, go on here.

**Get it from there, and give it to the server that runs.** It comes like an account from another server. Nobody else hears that it was gone, so all that others have of it stays: followers, likes, notifications. What it has written after that moment is lost: tell its owner. In bash, with the settings of the server that runs:

```bash
DID=did:plc:..                                          # as the log says it
WAS=2026-12-24T15:38:19.659Z                            # and the moment
HOST=https://pds.example.com                            # the server that runs
PASSWORD=$(openssl rand -hex 16)                        # for its owner, who should take another one
admin() { curl -sS -K <(printf 'user = "admin:%s"\n' "$DIAMONDBACK_ADMIN_PASSWORD") -H 'Content-Type: application/json' "$@"; }

# 1. The backup as it was then, in another folder, and a server on it that nobody else can reach. It needs another name, and to know whose accounts it has. It mustn't wait for the end of the one that runs, as that is to go on.
diamondback restore --no-wait --before "$WAS" ~/then
diamondback renumber --without-looking ~/then
( unset $(compgen -e DIAMONDBACK_BACKUP_) DIAMONDBACK_CRAWLERS DIAMONDBACK_CLIENT_HEADER
  DIAMONDBACK_HOSTNAMES_BEFORE=$DIAMONDBACK_HOSTNAME DIAMONDBACK_HOSTNAME=then.invalid DIAMONDBACK_PLC_WRITES=false DIAMONDBACK_LISTEN=127.0.0.1:2599 DIAMONDBACK_DATA=~/then exec diamondback ) &
THEN=http://127.0.0.1:2599
until curl -sf "$THEN/xrpc/_health" > /dev/null; do sleep 1; done

# 2. A session there. With a YubiKey that takes a touch, so its keys go first, there alone. If it has none, the answer says so, and that is all right
admin "$THEN/operator/yubikeys/remove" -d "{\"account\":\"$DID\"}"
admin "$THEN/xrpc/com.atproto.admin.updateAccountPassword" -d "{\"did\":\"$DID\",\"password\":\"$PASSWORD\"}"
curl -sS "$THEN/xrpc/com.atproto.server.createSession" --json "{\"identifier\":\"$DID\",\"password\":\"$PASSWORD\"}" > then.json
OLD="Authorization: Bearer $(jq -r .accessJwt then.json)"
SERVICE=$(curl -sS "$HOST/xrpc/com.atproto.server.describeServer" | jq -r .did)
TOKEN=$(curl -sS -H "$OLD" "$THEN/xrpc/com.atproto.server.getServiceAuth?aud=$SERVICE&lxm=com.atproto.server.createAccount" | jq -r .token)

# 3. What is left of it here goes, and it comes anew, with the same DID, and is off. The answer says that nobody else hears of that.
admin "$HOST/xrpc/com.atproto.admin.deleteAccount" -d "{\"did\":\"$DID\"}"
jq "{did, handle, email, password: \"$PASSWORD\"}" then.json | curl -sS -H "Authorization: Bearer $TOKEN" "$HOST/xrpc/com.atproto.server.createAccount" --json @- > here.json
NEW="Authorization: Bearer $(jq -r .accessJwt here.json)"

# 4. Its records, its files and its preferences
curl -sS "$THEN/xrpc/com.atproto.sync.getRepo?did=$DID" > repo.car
curl -sS -H "$NEW" -H 'Content-Type: application/vnd.ipld.car' -X POST -T repo.car "$HOST/xrpc/com.atproto.repo.importRepo"
while MISSING=$(curl -sS -H "$NEW" "$HOST/xrpc/com.atproto.repo.listMissingBlobs" | jq -r '.blobs[].cid') && [ -n "$MISSING" ]; do
  for cid in $MISSING; do
    curl -sS -D head -o blob "$THEN/xrpc/com.atproto.sync.getBlob?did=$DID&cid=$cid"
    curl -sS -H "$NEW" -H "$(grep -i '^content-type:' head | tr -d '\r')" -X POST -T blob "$HOST/xrpc/com.atproto.repo.uploadBlob"
  done
done
curl -sS -H "$OLD" "$THEN/xrpc/app.bsky.actor.getPreferences" | curl -sS -H "$NEW" "$HOST/xrpc/app.bsky.actor.putPreferences" --json @-

# 5. Its new key into the DID, and on
admin "$HOST/operator/identity" -d "{\"did\":\"$DID\",\"do\":\"publish\",\"send\":true}"
curl -sS -H "$NEW" -X POST "$HOST/xrpc/com.atproto.server.activateAccount"
```

**An account that had YubiKeys has none now.** Its owner has to add them again on `/account/yubikeys`, and until then the password is enough: tell them. This goes for an account that is shut too (`HAS A YUBIKEY, AND SOMETHING OF IT CAN'T BE READ`): deleting it is all that the server lets you do with it, and nobody else hears of that either.

**An agent's account** (`DIAMONDBACK_AGENT_PRINCIPALS`) can't come this way: the server says in step 2 that agents can't move. Whoever it belongs to makes another one, and you delete this one.

If you want to be rid of an account instead, say the first command of step 3 twice: the first time it goes here, and the second time everybody hears that it was deleted.

Then stop the server on `~/then`, and remove that folder, `repo.car`, `then.json` and `here.json`: they have everybody's secrets in them. [MOVING.md](MOVING.md) says what else may be to do for a `did:web`, for spaces, and if an answer isn't what it should be.

**If you do nothing it stays off.** An operator who turns it on again all the same (`com.atproto.admin.updateSubjectStatus` lifts the takedown, and its owner can activate it) has an account that lacks something.

### Ringing

**Have something ring when `state` isn't `well` for ten minutes**, or when the server doesn't answer. The log has the same in words: a line in capitals after five minutes, then each hour, and one when it has caught up.

From another machine, with the emergency sheet and without the server:

```bash
diamondback check-backup --within 10
```

It compares all that the newest point needs with what is there, says how old that is, and ends with 0 if it could be restored, and with 1 if something is missing, a picture too, or if the last sign is more than so many minutes old. What the server has named and not sent yet, `is still on its way`: that is no loss as long as the server runs, and the status stays 0, but with `--within` it may be on its way for so many minutes and no longer. It reads names and sizes, and the last day's log. With `--all` it reads and opens every object that is needed,
so a disk that has lost something shows. That takes as long as a restore, and costs as much, so once a month is enough for a bucket, whose keeper looks after the sums too. **Only a restore puts it all together.** It can't know of a picture that the server itself hasn't got, as after a restore that ended with 4: the server's log names those at its start. (Programs from before 2026-12-24 end with 0 when pictures are missing. There look for `is missing`.) With `deploy/` it is `deploy/backup check`.

## A drill

A backup that nobody has restored is a hope. Do this once after setting it up, and then every few months. It doesn't disturb the server that runs.

1. On another machine, take the emergency sheet **from the place where you keep it**, and do steps 1 and 2 of [At three in the morning](#without-deploy), with another folder: `diamondback restore ~/drill`.
2. After a minute at the most it says `THE OLD SERVER STILL RUNS`, and here that's as it should be. The lines before have to say that it `IS THERE`, that each of the secrets `is the one that the old server had`, and nothing of `LACKS` or `DAMAGED`. Note how long it took.
3. If you want to see it answer, start it **without any `BACKUP_` setting, without `CRAWLERS`, with `PLC_WRITES=false`**, on another port, and where nobody else gets to it. A server that finds restored data and no backup in its settings refuses to begin with them, so `renumber` says first that this is meant:

   ```bash
   unset $(compgen -e DIAMONDBACK_BACKUP_) DIAMONDBACK_CRAWLERS DIAMONDBACK_CLIENT_HEADER
   diamondback renumber ~/drill
   DIAMONDBACK_PLC_WRITES=false DIAMONDBACK_LISTEN=127.0.0.1:2599 DIAMONDBACK_DATA=~/drill diamondback
   curl 'http://127.0.0.1:2599/xrpc/com.atproto.sync.listRepos?limit=3'          # from another terminal
   ```

   It has the accounts' keys, so it must never be on the internet beside the real one.
4. Stop it, and remove the folder and the sheet. Both have everybody's secrets in them. **Don't keep the folder for a bad day**: it is as old as the drill. If somebody starts it all the same, with the settings of the backup, it says that the backup has more, and ends.

## After a restore

`GET /operator/backup` (or `deploy/backup state`) says under `restored` how many accounts are still to be looked at, and what was found:

- An account that has moved away since the point, or whose DID has ended, is turned off here, and nobody hears of it.
- An account that waits for its DID's document is tried again every ten minutes. If that goes for all of them, `PLC_URL` names a directory that has never heard of them.
- **An account that somebody has deleted here after the point is there again.** Nobody can tell it from any other. Look into your own notes, and delete it once more. The same goes for takedowns.
- A sign-up that was under way: the log names DIDs that may be in the directory without an account. Leave them as they are, and **don't end them with `END_DIDS`**. The old server may have made the account a moment later.

**A password that was changed after the point is the old one again.** Tell whoever did that.

**Others hear of the accounts that are here, one after the other, and those that wrote last come first.** An account that writes before its turn is heard at once. Bluesky's relay reads 2,600 events in an hour from a server that it doesn't know well, and 21,000 in a day, and whatever is beyond that waits, also what people post meanwhile. So the server keeps to 15,000 a day
(`BACKUP_ANNOUNCE`), and leaves the rest to them. An account has two events, or one if it is off:

| After | so many accounts were told of |
|---|---|
| the server has looked at all of their DIDs, ten in a second | 468 at once |
| an hour later | 760 |
| a day later | 7,470 |
| each day after that | 7,000 |

With a relay that takes more from your server, or a server that nobody follows, a larger number saves that time.

**What the network sees.** The firehose goes on with much higher numbers than before. Whoever has a number of the old server from after the point is told that something is missing, and gets everything from there on. Each account gets a new commit of the records that it has here, so whoever has other ones notices, and fetches the repository. What was posted after the point is gone here, and goes elsewhere with that.

If you know a number of the old server's firehose that may be higher than what the backup knows, such as the one that a relay says it has, give it: `--behind 128491234934784`. It is hardly ever needed, since the numbers jump over more than a terabyte.

## Going back on purpose

**To a moment before a mistake,** or before a break-in: stop the server, move its data folder away, and

```bash
diamondback restore --before 2026-12-22T03:12:00Z "$DIAMONDBACK_DATA"      # in UTC. With deploy/: deploy/restore --before ..
```

It says which moment it is. If a part of the log is gone that may be from before the moment that you asked for, the last line says so, and the status is 4. **Programs from before 2026-12-24 may say nothing then, and end with 0.** With one of those compare the time behind `IS THERE, as .. was at` with the one that you asked for: if more has been written in between, that is gone.

**All that was written since then is lost.** All sessions and app passwords end, as somebody may have changed a password since that moment because it was stolen. With `--keep-sessions` they stay.

**What `--keep-sessions` risks:** all that was ended after that moment is good again. A session that somebody has signed out, one of a thief that a new password has ended, an app password that was revoked, the access of an app, an account without the YubiKey that its owner has added since. Nobody can tell those from the others, as the backup's moment knows nothing of it. What began after that moment is never good again. Use it for a mistake of your own, and not after a break-in. A restore of the newest moment keeps sessions by itself, and there it is
about the last second or so. `--end-sessions` ends them there too.

**To a copy of the data folder that you have made yourself,** as before an update. A server with a backup refuses to start with it, and says `THIS SERVER'S DATA ARE OLDER THAN ITS BACKUP`. It is right: it would give out the firehose's numbers a second time, and whoever follows it would miss events and never hear of it. If you mean it:

```bash
diamondback renumber "$DIAMONDBACK_DATA"
```

Then the numbers jump ahead, others hear of all accounts, and the server goes on with that copy and with its backup. **All sessions end, and the access of all apps**, so everybody signs in again: the server that went on may have given out tokens that would count here some day. App passwords are as they were in the copy, also those that somebody has revoked since. A program from before 2026-12-24 ends none here: use the newest one for this. After a break-in, or if nobody knows, `--end-sessions` ends those too. It works without a backup too. The server that had newer data must be over for good. So this waits until nothing has come from it for three minutes. If you know that it has ended, `--old-has-ended` says so.
An update of `deploy/quick` that is taken back does this by itself, and so does `docker compose run --rm do back` with `docker/`.
If the copy had gone on by itself, as while the bucket was away, the backup begins anew with it. Until the log says `THE BACKUP IS WHOLE` a restore brings what the old server had, and its last line says so.

**If you have done this with a program from before 2026-12-23, 09:45 UTC**, a restore of that backup may bring accounts whose records can't be read, though the state is `well`: the backup went on from the old server's log also if the copy had gone on by itself. Start a newer program within a day after `renumber`. It looks at that, says
`NOTHING THAT IS IN THE BACKUP SINCE .. CAN BE COUNTED ON`, and begins the backup anew. If more time has passed, give it another `BACKUP_PREFIX` once, or another `BACKUP_FOLDER` if the backup is in a folder, where the prefix counts for nothing. Then all is copied anew. Moments from in between can't be restored.

The same command is for **restored data that you mean as they are**, although the backup has more by now, and for those that are to go on with another backup than the one that they are from: say it with the settings of the old one, and start the server with the new ones. If there is no way to the old one any more, `--without-looking`.
Then nobody has seen whether you leave anything behind.

If you see that line and haven't put back anything, the disk has lost something. Then don't renumber. Restore.

## If somebody breaks into the server

They have its key for the bucket. **Whatever they add there, nothing goes by it**: every name has a tag at its end that takes the backup's own key, and what has none doesn't exist for the server, for a restore and for `clean-backup`, but all three say so. What they remove or spoil is another matter:

1. Turn on **versioning** for the bucket, and if there is **object lock**, a retention of some weeks.
2. Give the server a key that may write, read and list, but not delete, and set `BACKUP_DELETES=false`:

   ```json
   {"Version": "2012-10-17", "Statement": [
     {"Effect": "Allow", "Action": ["s3:PutObject", "s3:GetObject"], "Resource": "arn:aws:s3:::my-bucket/*"},
     {"Effect": "Allow", "Action": "s3:ListBucket", "Resource": "arn:aws:s3:::my-bucket"}]}
   ```

   Whoever has that key can still overwrite an object, and then the version before is there.
3. Every few weeks, from another machine and with another key that may delete, remove what is no longer needed: `diamondback clean-backup`, with all of the server's settings for its backup. `check-backup` says how much that is. Let the bucket remove **old versions** after some weeks, and only those. A busy server makes 260,000 small objects in a month (`BACKUP_EVERY` is 10 then, and
   with 1 it would be 2.6 millions). They hold up neither the server nor a restore, but each has cost a request to write, and lists of them take a request for a thousand.

**With versions, the backup as it was at a moment before the break-in** is a folder that some tool copies from the bucket: with rclone that is `rclone copy --s3-version-at 2026-12-21T12:00:00Z remote:my-bucket/PREFIX ~/copy`, and then `BACKUP_FOLDER=~/copy` in the place of the bucket's settings. We haven't tried this with a bucket that somebody had broken into.

After a break-in, restore from before it with `--before`, and then `diamondback renumber`, both with the old settings. Then change `SESSION_SECRET`, `ADMIN_PASSWORD` and the bucket's keys, make another `BACKUP_KEY` with a new `BACKUP_PREFIX`, or an empty `BACKUP_FOLDER`, and start the server. The accounts' signing keys and the rotation key were on that server too. [PUBLIC.md](PUBLIC.md), section 11, says how all of them get new ones.

**In a folder a new `BACKUP_PREFIX` does nothing**: it is for buckets. There the new backup needs another, empty `BACKUP_FOLDER`. With `docker/` all of this is a list of commands: [DOCKER.md](DOCKER.md#after-a-break-in).

## What it costs

**One account can make the backup grow far beyond what it has on your disk**, as whatever it writes and deletes stays for `BACKUP_KEEP` days and one more. That matters on a server where strangers can sign up. Reckoned from the limits, and not tried, with an `ACCOUNT_DATA` of 2 GB as `deploy/` has it: in a day 1.8 GB of the log, 5.2 GB of uploads, two whole repositories of 2 GB while it is off, and some 6 GB because the store writes its files anew. **That is
some 18 GB in a day and 270 GB in the 15 days that stay, for each account that does its worst**, and twice as much for one that changes its password each day. With N such accounts it is N times that, and nothing here limits it. Somebody who uses Bluesky's app all day comes to some 30 MB of log in that time, beside the pictures. 

What to do about it:

- **Look who it is.** Once a day the log says how much went to the backup, how much was removed, and whose most of it is: `in the last day 812 MB went there, and 790 MB of old objects were removed. Most of it is from account 7 (500 MB), account 12 (31 MB)`. `lastDay` in `GET /operator/backup` has the same, with ten accounts. Before the first day is over it says what there was since the start. The bucket's keeper can tell you too when it
  grows faster than usual.
- **Take that account down**, if it is somebody who wants to do harm: from then on it brings nothing more. What is there goes after `BACKUP_KEEP` days.
- **Give invite codes** to people whom you know (`INVITE_REQUIRED`), and take **a smaller `BACKUP_KEEP`** if you can't: the backup is as good, and goes back less far.

Measured with Rattle's program and `tools/backup/large.py`: a server with 1,000,000 records and 5,000 blobs, 1.6 GB, while four clients wrote and read as fast as they could. The machine had much other work, so the times are rather too long.

| | A folder on the same disk | MinIO, through the egress proxy |
|---|---|---|
| the first backup | 8 to 15 s, with 7 to 8 s of processor time | 34 to 37 s, with 17 to 18 s |
| the most memory in that time | 335 to 400 MB, and 320 without a backup | 340 to 370 MB |
| processor time for 1,000 writes and 1,000 reads | 0.24 to 0.27 s, and 0.21 to 0.24 without | 0.27 to 0.32 s, and 0.20 to 0.23 without |
| bytes sent for each byte that the log grew | 1.2 to 2.3 | 1.4 to 3.1 |
| at risk | what was written in the last second | the same |
| `check-backup` | 1 to 2 s | 2 to 4 s |
| `restore` | 7 to 18 s, 360 to 500 MB of memory | 14 to 20 s |
| what the first start after it does beside the usual | 2 s | 6 s |

Clients didn't notice the first backup: half of the writes took 1.3 ms and 99 of 100 less than 11 ms, as before.

The log of the last two days is there twice, in small pieces as it was sent, and in larger ones that are quicker to restore. So a disk that spoils one of these costs nothing.

**Requests** can cost more than room does. While somebody writes, a piece of the log goes out each second, so up to 86,400 a day. Where a thousand of these cost half a cent, that is some 13 dollars in a month. With `BACKUP_EVERY=10` it is a tenth of that, and ten seconds are at risk. A server on which nobody writes sends one small object a minute.

**After a start** the first piece goes out once the server knows where its log goes on in the bucket. That takes 30 lists at the most, so some five seconds where each takes 0.15 s. Reckoned, and not tried. Until then `GET /operator/backup` says `starting`.

Deleted data stay in the backup for `BACKUP_KEEP` days, and for up to a day more: posts, accounts, and the hashes of old passwords.
