# With docker compose, behind a Cloudflare tunnel

For whoever has a machine at home with Docker, such as one with Unraid, and a domain at Cloudflare. No port of the machine or of the router is opened, and nobody outside sees its address.

> [!WARNING]
> **This is an experiment**, as the [README](../README.md) says: a server that is days old, in a language that is a research preview. If you put an account on it that you care about, have a [backup](#backups), and [a copy of the keys](#the-keys).

- [What it is made of](#what-it-is-made-of), and [what you need](#what-you-need)
- [From nothing to a server](#from-nothing-to-a-server): the image, the tunnel, the settings, the first account
- [The keys](#the-keys): **one of them can't be made anew**
- [Handles](#handles), [mail](#mail), [backups](#backups)
- [Everyday things](#everyday-things), each in one line
- [An update, and the way back](#an-update-and-the-way-back)
- [Another address](#another-address), and [other keys](#other-keys), as [after a break-in](#after-a-break-in)
- [Moving an account in](#moving-an-account-in), and [what is larger than 100 MB](#what-is-larger-than-100-mb)
- [On Unraid](#on-unraid)
- [What can go wrong](#what-can-go-wrong)
- [What holds it](#what-holds-it), and [what of the proof is true here](#what-of-the-proof-is-true-here)
- [Getting rid of a server with accounts on it](#getting-rid-of-a-server-with-accounts-on-it)

## What it is made of

    people -- Cloudflare -- tunnel (cloudflared) -- server -- egress -- the directory, relays, the AppView, mail, your bucket
                            \_________________ one network of their own _________________/

| Container | |
|---|---|
| `diamondback-setup` | looks at the settings and the folders at each start, makes the keys if there are none, and ends |
| `diamondback-network` | holds the network of the others, with a firewall in it |
| `diamondback-egress` | asks others. The server speaks no TLS, so all its requests go through here, and only those that the settings are there for |
| `diamondback` | the server |
| `diamondback-tunnel` | Cloudflare's own program. It connects to Cloudflare, and visitors come in by that connection |

**No port of your machine leads to any of them**, so nothing on it or in your network gets to the server past the tunnel. All start again by themselves, also with the machine.

## What you need

- **The image, and there is none to download.** Whoever makes it needs the server's program, and for that the compiler of Rattle, which is made from its source: four to six hours on 12 cores, once, with 32 GB of memory. The program then takes half a minute, or half an hour with its proof. That can be another machine than the one where it will run.
  **Or somebody who has it gives it to you**, as a file of some 13 MB: `docker save` there and `docker load` here, as in [step 1](#1-the-image). You trust them with all accounts then.
- Linux on x86-64 with a processor from 2013 or later (AVX2). `setup` says so if yours won't do.
- Docker 25 or later, with compose 2.24 or later. It was tried with Docker 29.10 and compose 5.8, with root and without.
- A domain whose DNS is at Cloudflare. The free plan will do.
- Some disk that is a disk: see [On Unraid](#on-unraid).
- For making the image, beside the program: a checkout of this repository, Docker, Python 3 and binutils.

## From nothing to a server

### 1. The image

You make it, on any machine with Docker, and bring it over, or somebody gives it to you. There are two kinds, by the program that is in it:

| | You have | |
|---|---|---|
| **The program with a proof** | a folder that `tools/rattle/build-proved COMMIT FOLDER` has made, with `diamondback` and `diamondback.made-from` in it | `docker/build --proved FOLDER` |
| **Any other build** | the program of the README's ["Getting started"](../README.md#getting-started), step 1 | `docker/build --program /tmp/diamondback-build/checked/diamondback.link` |

The last line that it prints is the image's name, such as `diamondback:1f2e3d4c5b-2cbca3d472`: the commit of the checkout and the beginning of the program's SHA-256. **That name goes into `.env`**, and it never means another image. So nothing that runs is changed by the next build.

**The proof is about the first kind only**, and about that very file: [MEMORY-SAFETY.md](MEMORY-SAFETY.md) says what it means. `docker/build` puts it into the image without changing a byte. With the second kind everything on this page works the same, but no proof speaks of it. To see which one you have:

```bash
docker image inspect -f '{{json .Config.Labels}}' diamondback:1f2e3d4c5b-2cbca3d472      # `program` is its SHA-256, and `verdict` says it in words
```

To bring it to the machine where it will run, and with it the two files that are needed there:

```bash
docker save diamondback:1f2e3d4c5b-2cbca3d472 | ssh root@tower docker load
ssh root@tower mkdir -p /mnt/cache/appdata/diamondback
scp docker/compose.yaml root@tower:/mnt/cache/appdata/diamondback/
scp docker/.env.example root@tower:/mnt/cache/appdata/diamondback/.env
```

As a file for somebody else it is `docker save diamondback:.. | gzip > diamondback.tar.gz`, and there `docker load < diamondback.tar.gz`. Tell them the program's SHA-256 by another way than the file, so that they can compare it with the label. If you keep your images in a registry, its name goes in front in `IMAGE`, and `PULL_IMAGE=missing` lets Docker fetch it there. As it stands Docker fetches none, so that nobody else's image of that name can come
in its place.

### 2. The tunnel

In [Cloudflare's dashboard](https://dash.cloudflare.com). The words in quotes are those of [Cloudflare's own page](https://developers.cloudflare.com/tunnel/get-started/) in December 2026:

1. "Networking", then "Tunnels", then "Create Tunnel". Give it a name, such as `pds`, and "Create Tunnel" once more.
2. It shows commands for installing cloudflared. **Don't run them.** Copy the long word that begins with `eyJ` out of one of them: that is the token. (Later it is under "Overview", "Tunnel token".) It goes into `.env` in the next step. "Continue" works only once the tunnel is connected, and you don't need it: go back to "Tunnels" and open yours.
3. "Routes", "Add route", "Published application":

   | | |
   |---|---|
   | Subdomain | `pds` |
   | Domain | `example.com` |
   | Path | empty |
   | Service URL | `http://localhost:2583` |

   That also makes the DNS record. `localhost` is right: cloudflared is in the same network as the server.
4. In the settings of the domain itself, see that WebSockets are on ("Network"), or no relay can read the server. Turn these off, as they change or refuse what relays and apps send: Bot Fight Mode, Browser Integrity Check, Email Address Obfuscation, Automatic HTTPS Rewrites, Rocket Loader, Under Attack mode.

**Make a new tunnel for this server.** With the token of one that runs elsewhere too, Cloudflare gives half of the visitors to the other place.

### 3. The settings

On the machine where it will run, in the folder with `compose.yaml` and `.env`. Everything is set in `.env`, and each line there has a sentence. It will have secrets in it, so `chmod 600 .env`. These have to be yours:

```bash
IMAGE=diamondback:1f2e3d4c5b-2cbca3d472   # what docker/build has printed
DIAMONDBACK_HOSTNAME=pds.example.com      # the name alone, without https://
TUNNEL_TOKEN=eyJ...
DATA_FOLDER=./data                        # on Unraid the whole path: /mnt/cache/appdata/diamondback/data
KEYS_FOLDER=./keys
```

A folder is a whole path, or begins with `./`. For `DATA_FOLDER=data` Docker looks for a volume of that name, and says that there is none.

**The name goes into the public record of each account.** Another one later is possible ([PUBLIC.md](PUBLIC.md#the-same-accounts-at-another-address)), and work for you and for the directory. So choose one that can stay.

**With the settings as they are in the example this is a server for people**: whoever has an invite code gets an entry in the PLC directory, where nothing can ever be removed, five relays hand on what is posted here, and whoever is signed in reaches any service. Before the first start `setup` lists whom the server will talk to, and what turns each of them off.
For trying things out, take `DIAMONDBACK_PLC_WRITES=false` and an empty `DIAMONDBACK_CRAWLERS`: then nobody can get an account here but by a did:web, and nobody else hears of the server.

### 4. The first start

```bash
docker compose run --rm setup      # looks at everything, and makes the keys. It says what is wrong, what to do about it, and whom the server will talk to
docker compose up -d               # after you have read that
docker exec diamondback pds state
```

The last one goes through all parts, and asks for the server by its name as a visitor would. Every line should begin with `ok` or `note`. A `WRONG` says what to do. The tunnel may take some seconds, and a new name some minutes until everybody knows it.

**Now [copy the keys](#the-keys).**

### 5. The first account

```bash
docker exec diamondback pds invite      # a code, good for one account. `pds invite 5` is good for five
```

In Bluesky's app: "Create account", and as hosting provider "Custom" with `https://pds.example.com`. There it asks for the code. Or make the account here:

```bash
docker exec diamondback pds account alice.pds.example.com alice@example.org      # prints a password
```

Read [Handles](#handles) before, as such a handle needs a DNS record. To bring an account that exists elsewhere, see [Moving an account in](#moving-an-account-in).

## The keys

`setup` makes four files in `KEYS_FOLDER`, and never writes over one that is there:

| | What it does | If it is lost |
|---|---|---|
| **`rotation-key`** | signs changes of the accounts' DIDs in the PLC directory | **Nobody can make it anew.** The accounts go on, but none of them can move away, change its handle, or get another key any more. For good, but for those whose owners have a key of their own in their DID |
| `backup-key` | encrypts the backups | the backups are noise |
| `session-secret` | signs sessions | everybody has to sign in again, and all app passwords end |
| `admin-password` | for the administrator's methods, which `pds` uses | `setup` makes another one |

What else is in that folder: `there-are-data` ([below](#what-can-go-wrong)), and the keys from before, once you have changed one.

**Copy them on the first day, before the first account**, and to another place than this machine and the bucket: a password manager, or paper. They don't change unless you [change them](#other-keys). `.env` belongs to them, since it says where the backups are.

```bash
docker exec diamondback pds keys      # prints all four, each with its name
```

The folder belongs to the server's user, so only root can look into it or write there. To put them back, write each into a file of its name in `KEYS_FOLDER`. `setup` closes them to others and gives them to the server's user. If there are data and no `rotation-key`, it makes none and starts nothing: with a new one the server would run, and you would hear of the loss only when somebody wants to leave.

**If `rotation-key` is really gone**: keep the server running, as everything but the DIDs goes on without it. Make a new one for accounts to come, by the first two commands of ["Other keys"](#other-keys). Then tell the others: whoever has a key of their own in their DID can put the new server key there ([MOVING.md](MOVING.md#the-old-server-is-gone-or-sends-no-code)).
Whoever hasn't can never leave this server, so it has to go on for as long as they want their account. Whoever still has the key, such as a thief, can move all of them.

## Handles

An account made here begins with a handle below the server's name: `alice.pds.example.com`. Others check it by asking that name over HTTPS, or by a TXT record in the DNS. **Over HTTPS that fails with Cloudflare's free certificate**, which is good for `example.com` and `*.example.com` and not for one part more ([Cloudflare says so](https://developers.cloudflare.com/ssl/edge-certificates/universal-ssl/limitations/)). An account whose handle can't
be checked works, but shows as `handle.invalid` elsewhere. So one of these, and `pds state` says which of them work:

| | What to do |
|---|---|
| **A handle of one's own**, `alice.example.org` or just `example.org`: best for few people | At the domain's DNS a TXT record `_atproto.alice.example.org` with `did=did:plc:...`, the account's DID. Then change the handle in the app. It stays the same wherever the account moves later |
| **A TXT record for a handle below the server's name** | The same: `_atproto.alice.pds.example.com`, for each account, in Cloudflare's "DNS". It goes with the server |
| **Handles beside the server**, `alice.example.com` | `DIAMONDBACK_HANDLE_DOMAINS=.example.com`, with a dot in front. In the tunnel a second route with the subdomain `*`, the domain `example.com` and the same service. Then look into "DNS" whether there is a record `*`, a CNAME to `TUNNEL-ID.cfargotunnel.com`, and make it if there is none. **Every name of the domain that has no record of its own then leads to this server** |
| **A certificate for `*.pds.example.com`** | Cloudflare sells one: "Advanced Certificate Manager". And a route with the subdomain `*.pds` |

## Mail

Without a mail server the PDS runs, but nobody can get a new password by themselves, or the code that they need for moving away. In `.env`:

```bash
SMTP_HOST=smtp.example.com
SMTP_PORT=465                             # TLS from the start. At any other port the server is asked for TLS first (STARTTLS), as at 587
SMTP_USER=postbox@example.com
SMTP_PASSWORD='with a $ or a # in it'     # in single quotes, or compose takes a $ for something else
DIAMONDBACK_MAIL_FROM=pds@example.com     # the mail server has to let you send as that
```

```bash
docker compose run --rm setup && docker compose up -d
docker exec diamondback pds mail you@example.org      # sends one, and says what is wrong if the mail server doesn't take it
```

The server itself doesn't know the password: the egress proxy has it. A mail server without TLS is refused.

**No more than 50 mails go out in an hour and 200 in a day** (`MAILS_AN_HOUR`, `MAILS_A_DAY`), and a fifth of that to one address. That is for the day when somebody has taken over the server: it goes out by your postbox and in your name, and your provider may close that. Whoever asks for a code when the limit is reached hears an error without a reason (a 500), and can ask again later. `pds state` says `WRONG  mail`. With hundreds
of accounts, or before many of them move away on one day, give it more, and look what your provider allows. A mail that the mail server refuses counts too. **All people here share these numbers**, and anybody can have a mail with a code sent to an account whose address they know. So whoever knows some of them can use up a day's mails, and until the next day nobody gets a code. You can still
give somebody a new password: `docker exec diamondback pds password`.

## Accounts for agents

Somebody here may want an account for each of their automated agents: programs that write for them, and that others should know as such. Name their account in `.env`, by its DID, and let the directory be written to more often, as each agent takes one of `PLC_WRITES_AN_HOUR`, which is 20 for all people together:

```bash
DIAMONDBACK_AGENT_PRINCIPALS=did:plc:...    # with commas between several
PLC_WRITES_AN_HOUR=60
```

```bash
docker compose run --rm setup && docker compose up -d
```

Then a program that they have let in makes these accounts, without invite codes. Each says in its DID whose agent it is, and can't change that, nor its handle, nor move away. It has no mail address: if its password is lost, give it another one with `docker exec diamondback pds password`. **Whoever holds an app password of that person can make agents too.** What they have made stays when that password is revoked, and so do its DIDs in the directory, for ever.

**The agents also stay, and go on writing, when that person's account is taken down or deleted.** Look first which there are: `docker compose logs` has a line "makes the agent account" for each, and the person's repository has a `link.ident.endorsement` record for each. Then take down or delete them one by one.

**Before you go back to a version that doesn't know agents yet, take both `DIAMONDBACK_AGENT..` lines out of `.env`**, or it doesn't start. Such a version doesn't know which accounts are agents: there one can change its handle, give itself a mail address, and take its DID away. What it does there stays.

## YubiKeys

People here can protect their account with a YubiKey: then their password alone lets nobody in. Yubico's own service checks each touch, and wants to know who asks. Get an ID and a key for that at [upgrade.yubico.com/getapikey](https://upgrade.yubico.com/getapikey/), for a mail address and a touch of any YubiKey, and write both into `.env`:

```bash
DIAMONDBACK_YUBICO_ID=12345
DIAMONDBACK_YUBICO_KEY=...                # as Yubico shows it. It is a secret
```

```bash
docker compose run --rm setup && docker compose up -d
```

Then whoever has an account opens `https://YOUR-HOSTNAME/account/yubikeys` and adds theirs. **Two are better than one**, in case one gets lost: there are no backup codes. When the first one is added, all apps are signed out. Bluesky's app then asks for a code when signing in: click into the field and touch the key. App passwords go on without a touch, so remove those that nobody needs. The page also shows the account's address: without a key, whoever reads the mails there can set a new password and needs nothing else, and the page says so before the last key goes.

**If somebody has lost all their keys** only you can help. Make sure that it is really them: a mail alone doesn't prove that, as a stolen postbox is one of the things that the key is there for.

```bash
docker exec diamondback pds yubikey                                      # who has one
docker exec diamondback pds yubikey alice.pds.example.com                # theirs, and the account's address. Is it still its owner's? Without a key a mail there is enough
docker exec diamondback pds yubikey alice.pds.example.com --remove       # takes all of them away. With the first 12 letters of a key behind it, only that one
```

All apps and browsers of that account are signed out then, whether the last key goes or only one, and also if its owner removes one at `/account/yubikeys`. **App passwords go on.** So if a key was stolen and not lost, its owner should look through their app passwords and remove all that they don't know. `pds password` gives a new password, which removes all of them, and leaves the keys.

- **Don't take the two settings out once somebody has a key.** They don't fall back to the password alone: they can't sign in until the settings are back. `setup` and `pds state` say so. Another ID and key from Yubico are as good as the first ones, so there is no need to keep a copy.
- **If Yubico can't be reached**, nobody with a key can sign in for that long. Whoever is signed in stays so.
- **What Yubico hears** is the code, which names the key, and your ID. It doesn't hear who signs in, or where. The egress proxy lets questions to `api.yubico.com` out only with these settings, and only this one question.
- **Restored data have the keys that they had then.** So with data from before somebody added theirs, that account is open to the password alone again, until they add it once more. The same goes for the way back to a copy.
- **The way back to a program from before there were YubiKeys**: that one doesn't start until you take both settings out. Then whoever has a key **can't sign in there with their password at all**, with or without a touch. App passwords and sessions go on. If you give somebody a new password there, or they get one by mail, that password **is enough by itself, for as long as the older program runs**. Back at the newer one it takes the touch again, and **whoever got a new password there is signed out everywhere**: the first start ends all sessions, apps and app passwords of that account, as some of them may have begun with the password alone. The same goes for an account with YubiKeys that the older program has taken down, or let in again, as nobody can tell any more who was signed in there. The log names each such account. If the program that you went back to is the first one that had YubiKeys (2026-12-24), all of this works there as here, and a trip there costs little: but an account with YubiKeys that got a new password there, or was taken down or let in again, loses its app passwords, and `renumber` there costs all accounts with YubiKeys theirs. What was done there stays done: look whether the account still has its owner's address (`pds yubikey HANDLE` shows it), and give it a new password if somebody else may know this one.

## Backups

Everything that the server keeps can go to an S3-compatible bucket, to a folder on another disk, or to both, encrypted and a second behind. [BACKUPS.md](BACKUPS.md) has all of it, above all [what to do when somebody breaks in](BACKUPS.md#if-somebody-breaks-into-the-server). Files stay on the server's own disk too: a bucket is for the backup only.

```bash
DIAMONDBACK_BACKUP_BUCKET=https://s3.eu-central-1.amazonaws.com/my-bucket
DIAMONDBACK_BACKUP_REGION=eu-central-1
DIAMONDBACK_BACKUP_ACCESS_KEY=...
DIAMONDBACK_BACKUP_SECRET_KEY='...'
BACKUP_FOLDER=/mnt/disk2/backup/diamondback      # or this, or both
```

Then `docker compose run --rm setup && docker compose up -d`, and after a while `docker exec diamondback pds state` says `ok  backup`. Until then there is nothing to restore.

- **A copy of the data folder that some tool makes while the server runs is no backup**: its files are from different moments. And whoever puts back an older copy has [more to do](BACKUPS.md#going-back-on-purpose) than that.
- **Turn on versions for the bucket, and never give it a rule that removes what is old**, but for old versions.
- A bucket in your own network goes by its address: `http://192.168.1.20:9000/my-bucket`. One with a name, or a certificate, has to have its address in `HOME_ADDRESSES` too, as `192.168.1.20:443`. The proxy lets the server's backups go there, and nothing else that anybody asks for.
- **If the disk with `BACKUP_FOLDER` isn't there** after a restart, Docker puts an empty folder in its place. The server goes on without that backup, and `pds state` says `WRONG  backup .. IS THE DISK THERE?`. Mount it, and `docker compose restart server`. `setup` refuses to begin a new backup in there, and with it `docker compose up` and `start`. To go on without that disk for now, write `BACKUP_FOLDER=` into `.env`.
- `BACKUP_FOLDER` may be on another machine that is mounted here (NFS, SMB), or on `/mnt/user`. The data may not. With SMB nobody can give a file away, so the mount itself has to say `uid=10001,gid=10001`. We have tried none of these three.
- Could it be restored now? `docker exec diamondback pds check-backup --within 10`. The exit status says it, so a timer can ring by it.

### A restore

On the same machine or on a new one. You need the image, `compose.yaml`, `.env` and the keys, as copied above.

1. **Make sure that the old server is over**, with `docker compose down` where it was. It must never start again with its old data.
2. Let `DATA_FOLDER` name a folder that is empty or not there yet. Keep the old one for now, if there is one.
3. ```bash
   docker compose run --rm do restore
   docker compose up -d
   docker exec diamondback pds state
   ```

**The last line says whether all is there**, and so does the exit status, as in the table in [BACKUPS.md](BACKUPS.md#at-three-in-the-morning): 0 if it is, 2 if a key is another one, 4 if something is missing, or may be. Then the data are there all the same, and the last line says what they lack, such as three pictures. Read that before you start it. 1 is anything else: it says why, and the same command goes on where it was. The other commands of that page go the same way: `docker compose run --rm do restore --before 2026-12-22T03:12:00Z`, and with the server stopped `do refetch 7` and `do renumber`, without naming the folder.

**Do it once now, as a drill**: copy `compose.yaml`, `.env` and `keys` into another folder, write `COMPOSE_PROJECT_NAME=drill`, `DATA_FOLDER=./data` and `KEYS_FOLDER=./keys` into that `.env`, so that nothing there names the folders of the real one, and run the restore there. A `BACKUP_FOLDER` has to be its whole path. It says `THE OLD SERVER STILL RUNS`, as it should. **Don't** start it: it would answer in your server's place. Then `docker compose down --volumes` there, or two containers of the drill go on for ever, and remove that folder.

## Everyday things

From any folder and without this repository, but for those with `compose`, which want the folder with `compose.yaml`:

| | |
|---|---|
| How is it? | `docker exec diamondback pds state`. The exit status is 1 if something needs you |
| An invite code | `docker exec diamondback pds invite` |
| An account | `docker exec diamondback pds account alice.pds.example.com alice@example.org` |
| A new password for somebody | `docker exec diamondback pds password alice.pds.example.com`. It prints one, and ends all their sessions |
| Somebody has lost their YubiKey | `docker exec diamondback pds yubikey alice.pds.example.com --remove`: [YubiKeys](#yubikeys) |
| What the server says | `docker logs diamondback`, and the same with `-egress`, `-tunnel`, `-network` and `-setup` behind the name |
| Follow all of them | `docker compose logs -f` |
| The backup | `docker exec diamondback pds check-backup` |
| A restore | `docker compose run --rm do restore` |
| Does mail work? | `docker exec diamondback pds mail you@example.org` |
| The keys | `docker exec diamondback pds keys` |
| Anything else that an administrator may ask | `docker exec diamondback pds ask 'com.atproto.admin.getAccountInfo?did=did:plc:..'`, or with a body `pds ask POST com.atproto.admin.updateSubjectStatus '{..}'`. Also the server's own, such as `/operator/backup` and [`/operator/identities`](PUBLIC.md#the-same-accounts-at-another-address). It has the password, so nothing has to come from outside |
| After a change in `.env` | `docker compose run --rm setup && docker compose up -d`. The first looks at it while the server goes on. With `up` alone a mistake in `.env` is told only when the server has been stopped already. The second starts again what the change is about, and nothing else |
| Stop it for good | `docker compose down`. The data and the keys stay where they are. Without `--volumes`, or it forgets which rotation key it had. After `docker compose stop` it comes back with the next start of the machine |

There is no shell in the image, so `docker exec -it diamondback sh` finds nothing.

## An update, and the way back

Make the new image from a newer checkout, or get it, and bring it over as before. Look whether the newer `compose.yaml` and `.env.example` have something new, and take it over. Then write its name into `.env`, as `IMAGE=diamondback:1f2e3d4c5b-2cbca3d472`, and:

```bash
docker compose run --rm setup && docker compose up -d
```

**With another program than before, the server first makes a copy of the data by itself**, as `before/20261223T101500Z-2cbca3d472` in `DATA_FOLDER`. That takes as long as the disk needs for everything but the files that people have uploaded: those never change, and the copy has the same ones by another name. The server is away meanwhile, and whoever writes just then tries again. If there is no room for the copy
the new program doesn't begin, and `setup` says so before you stop the old one. `COPY_BEFORE_UPDATE=false` does without. If the copy takes longer than some six minutes, `up` stops waiting and leaves the tunnel out. Then `docker compose up -d` once more, when `docker logs diamondback` says that the copy is whole.

**A copy goes after two weeks.** It has the keys of all accounts and their posts, also of those that somebody has deleted since.

**Back:** write the name of the image that you had, and the same two commands. The data stay as they are, with all that was written since. An older program can read what a newer one has written as long as nothing new is in it: `crates/server/DESIGN.md`, "An older program", says what that means. If it can't, or if the new one has spoilt something, there is the copy, and **all that was written since is lost to the
server**. With the older name in `IMAGE`:

```bash
docker compose stop server
docker compose run --rm do back      # the newest copy that is from this program
docker compose up -d
```

**Everybody has to sign in again then**, in all apps. App passwords, passwords and YubiKeys are those that the copy has: what somebody has revoked or changed since is as it was before, so tell whoever did.

If the program that you go back to is itself from before 2026-12-24, it leaves the sessions that the copy has. **And a session that began since the copy can be good again there**, once two or three things have ended the sessions of its account, as a takedown and its end do: that program counts them, and comes to the same number a second time. So if you go back because of a thief, give the server [another session secret](#other-keys) before it starts, which ends all sessions and app passwords. When a newer one starts again it ends the sessions of all accounts with YubiKeys, and app passwords that somebody may have made there without the key. **It knows by what `do back` and `renumber` write down.** If you put a copy back by hand and start the older program without `renumber`, nothing says so, and what somebody got there may stay good. Then change the session secret.

What was written since the copy isn't deleted: it is in `before/aside-..`, and nowhere else are the accounts that were made since, with the keys that sign for them. No server may ever start with those data. Nobody removes that folder but you, and `pds state` reminds you of it. If the command is cut off, the same one goes on, and nothing begins with the data before it is done. Once it is done, the same one does nothing more: to go back to a copy that is older still, it is `do back --further`.

With a backup and a program from before 2026-12-23, 09:45 UTC, the backup has to begin anew before `docker compose up -d`: with another `DIAMONDBACK_BACKUP_PREFIX` in a bucket, and in another, empty `BACKUP_FOLDER` ([why](BACKUPS.md#going-back-on-purpose)). It does no harm with a newer one.

**cloudflared** has its version in `compose.yaml`, with a digest. Another one goes into `.env` as `CLOUDFLARED=cloudflare/cloudflared:VERSION`. Look for a new one every month or so.

## Another address

The name of the server is in the directory for each account, and the relays know it. So `setup` refuses another `DIAMONDBACK_HOSTNAME` once there are data, unless `.env` says that it is meant. What it means, and what the answers below say, is in [PUBLIC.md](PUBLIC.md#the-same-accounts-at-another-address). Here it goes like this:

1. In Cloudflare's dashboard a second route of the same tunnel, for the new name, as in [step 2](#2-the-tunnel). Leave the old one for some days.
2. In `.env`, and then `docker compose run --rm setup && docker compose up -d`:

   ```bash
   DIAMONDBACK_HOSTNAME=new.example.com
   DIAMONDBACK_HOSTNAMES_BEFORE=pds.example.com
   ```
3. Once it runs, ask the relay to read the new name, so that it is there when the accounts change. The server asks it too, but maybe late: what has gone out under the old name within the hour counts for its limit as well.

   ```bash
   curl -X POST -H 'Content-Type: application/json' -d '{"hostname":"new.example.com"}' https://bsky.network/xrpc/com.atproto.sync.requestCrawl
   ```
4. Until each DID was changed, all of them name the old address. **Each gets an entry in the PLC directory, which stays there for good.** The first two lines only look, and the third does it:

   ```bash
   docker exec diamondback pds ask POST /operator/identities '{}'
   docker exec diamondback pds ask /operator/identities                      # again, until "state" is "over". Nearly all should be "would change". If it "stands", "why" says what for
   docker exec diamondback pds ask POST /operator/identities '{"send":true}'
   ```

   It needs `DIAMONDBACK_PLC_WRITES=true`, and goes on by itself after a restart. The proxy lets out 20 in an hour: with more accounts give `PLC_WRITES_AN_HOUR` more for that day.

A handle below the old name becomes the same one below the new name. TXT records that you have made for handles have to be made for those, too.

## Other keys

One at a time, or all of them. Each command says what it means, and the server takes a new key at its next start:

```bash
docker compose run --rm setup new-key session-secret      # everybody has to sign in again, and all app passwords end
docker compose run --rm setup new-key admin-password
docker compose run --rm setup new-key backup-key          # the backup begins anew, and wants another place: see below
docker compose restart server
```

**With another `backup-key`** the backup begins anew, and wants a place of its own. In the old one it works too, but what the old key has written there is a stranger's to it, and `pds state` says `WRONG  backup .. STRANGERS` for as long as that is there. So for a bucket write another `DIAMONDBACK_BACKUP_PREFIX`, and for a folder another `BACKUP_FOLDER`, which has to be empty. With both, both. Then `docker compose up -d` before the `restart`. The old key stays in the file `backup-keys-before`, and with it the old backup can still be restored: until the new one is whole there is only that.

**Another `rotation-key`** goes in steps, as nobody can ever make it anew, and each DID has to hear of it:

```bash
docker compose run --rm setup new-key rotation-key                # shows it. NOW COPY IT to where you have the others. Nobody uses it yet
docker compose run --rm setup new-key rotation-key --copied       # from here on it is the one, and the old one is in rotation-keys-before
docker compose restart server
docker exec diamondback pds ask POST /operator/identities '{}'    # looks, as above. Then GET, and then with "send"
```

With `'{"do":"rekey"}'` in the place of `'{}'`, and `'{"do":"rekey","send":true}'`, each account also gets a signing key of its own that nobody has seen yet. After a restart in the middle that one waits for `pds ask POST /operator/identities/go-on`. **Until a DID was changed, whoever has the old key can change it.** Once the round is over and nobody is left who `would change` or was refused:

```bash
docker compose run --rm setup new-key rotation-key --done         # the server forgets the old one. It is in rotation-keys-over then
docker compose restart server
```

**Nobody checks that for you.** If accounts are `locked` afterwards, it was too early: give `rotation-keys-over` in `KEYS_FOLDER` the name `rotation-keys-before` again, and restart the server. Keep your own copy of the old one for as long as a DID may name it. And [copy the keys](#the-keys) again.

### After a break-in

If somebody may have been in the server's process, or on the machine. **The order matters**: the old backup can only be read with the old `backup-key`, and the server doesn't begin with restored data unless somebody has said that they are meant.

1. `docker compose down`. If they were on the machine itself, go on with another one.
2. Back to a moment before it, if you know one and what was written since may be lost. Otherwise keep the data and go on with 3. In `.env` another `DATA_FOLDER`, which has to be empty, **and nothing else**. Then:

   ```bash
   docker compose run --rm do restore --before 2026-12-22T03:12:00Z
   docker compose run --rm do renumber
   ```

   If somebody has removed things from the bucket, take the versions that it has kept: [BACKUPS.md](BACKUPS.md#if-somebody-breaks-into-the-server).
3. All four keys anew, as above, the rotation key with its two steps. Another prefix or folder for the backup, and another key for the bucket from whoever runs it.
4. What the containers had besides: `TUNNEL_TOKEN` (make a new one in the dashboard, or a new tunnel) and `SMTP_PASSWORD`. The server has neither, but whoever was on the machine has.
5. Copy the keys, which `docker compose run --rm setup keys` prints without a server, and `docker compose up -d`. Then `rekey`, first without and then with `send`, and `--done`.
6. Tell the people. Their passwords are kept as hashes, and whoever had the data can try to guess them. Whoever has a key of their own in their DID may look there for changes that they didn't make.

## Moving an account in

[MOVING.md](MOVING.md) has the commands, for goat, for curl and with a web page, and says what comes along. Nothing in them is different here. Before the first person comes:

- `DIAMONDBACK_PLC_WRITES=true`, or the DID can't be changed. `PLC_WRITES_AN_HOUR` is 20, and each move and each sign-up takes one.
- **Mail works**, or nobody gets away again without your help.
- The keys are copied, and there is a backup.
- `DIAMONDBACK_BLOB_LIMIT` is as large as the largest file that they have. 300 MB is what Bluesky allows for a video.
- They have an invite code: `docker exec diamondback pds invite`.

Move an account that you don't care about first.

### What is larger than 100 MB

Cloudflare takes [100 MB in one request](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/4xx-client-error/error-413) on its free and Pro plans. What is larger gets a 413 from Cloudflare, and the server never sees it. What comes out of the server may be of any size.

| | |
|---|---|
| **An account that moves here** | The server fetches everything itself from the old one, past the tunnel, and goes on by itself after a restart: [startPull](MOVING.md#the-new-server-fetches-it). This is the way for large videos |
| **A repository of more than some 300,000 records** | startPull, or [in pieces](MOVING.md#a-repository-that-is-larger-than-a-proxy-lets-through) of 90 MB |
| **A new file** that somebody uploads here | 100 MB is the limit, whatever `DIAMONDBACK_BLOB_LIMIT` says |

## On Unraid

**The data must not be on `/mnt/user`.** That isn't a disk but a program, shfs, that shows all disks as one (FUSE). This server's promise is that what it has answered is there after a power cut, and for that it goes by three things that a disk's own file system does:

- **Syncs.** When the server asks for its log to be on the disk, shfs answers, and nobody outside of it can say what it has done.
- **Locks.** The lock that keeps a second server off the same data holds on one path only. We tried it: one program had the file locked by the path of the FUSE file system, and another locked it too, by that of the disk.
- **Reads that don't wait.** The server asks for what is in memory, and gives the rest to threads that may wait. FUSE doesn't know that question, so each read goes to such a thread. That is slow and nothing worse.

`setup` looks at the file system of each folder, and refuses this one. It names the path to take in its place: the same folder by its pool or its disk.

```bash
DATA_FOLDER=/mnt/cache/appdata/diamondback/data      # or /mnt/disk1/appdata/diamondback/data
```

- **The share must keep to that pool.** "Shares", then the share (`appdata`), "Secondary storage: None". Otherwise Unraid's mover takes files to the array at night, and they are gone for the server.
- **`/mnt/cache` is in memory if there is no pool of that name.** `setup` refuses a folder in memory.
- XFS, Btrfs and ZFS will do. On Btrfs and ZFS a full disk can stop the server, as space can't be set aside there; nothing is lost by that.
- With `ANY_FILE_SYSTEM=true` it takes any. We don't know what that costs after a power cut.
- `KEYS_FOLDER` may be anywhere that stays.

**Starting with the machine.** Before a shutdown Unraid stops each container, and Docker doesn't bring back one that was stopped if its policy is `unless-stopped`. The policy here is `always`, so it comes back. The order in which Unraid does this, and a machine that loses power, were tried with Docker in a box of its own, and not on Unraid itself.

**Don't use "Pause"** in the list of containers: [below](#what-of-the-proof-is-true-here) it says why. "Update" does nothing useful, as no registry has the image: [an update](#an-update-and-the-way-back) is another name in `.env`.

**For the terminal**: if `docker compose version` finds nothing, the plugin Compose Manager brings it. Everything under [Everyday things](#everyday-things) works there as it is.

## What can go wrong

If `docker compose up -d` says `service "setup" didn't complete successfully`, the reason is in `docker compose logs setup`. For the rest begin with `docker exec diamondback pds state`. If `up` was cut off itself, or some containers are only `Created`, `docker compose up -d` goes on.

| It says | What to do |
|---|---|
| `write the name of the image into .env` | `IMAGE` is empty: [step 3](#3-the-settings) |
| `No such image: diamondback:..` | the image isn't on this machine, or its name in `.env` has a mistake: `docker image ls diamondback`, and [step 1](#1-the-image) |
| `service "setup" refers to undefined volume data` | a folder in `.env` is a name alone. Write `./data` |
| `DIAMONDBACK_X is no setting. Is it ..?` | a mistake in a name. Without this its value would be lost without a word |
| `TUNNEL_TOKEN isn't a tunnel's token`, `.. is from a tunnel that is gone` | copy it anew: "Networking", "Tunnels", yours, "Overview", "Tunnel token" |
| `there is no name pds.example.com in the DNS` | the route in the tunnel's settings is missing: [step 2](#2-the-tunnel), 3 |
| `https://pds.example.com answers 502` or `404` | the route leads elsewhere. It has to be `http://localhost:2583`, and not another port or address |
| `.. can't find out this home's own address` | the egress proxy asks 1.1.1.1 over TCP at port 53 which address your home has, so that nobody can have it knock at your router's. Something in your network keeps that from it, such as a rule that sends all DNS to a server of your own. Let this machine reach 1.1.1.1 |
| `THERE IS NO FENCE` | the kernel has no nf_tables, or `NET_ADMIN` was taken out of `compose.yaml`. All goes on without it: [What holds it](#what-holds-it) |
| `can't be given to the server's user` | the folder belongs to somebody else and Docker may not change that, as when Docker runs without root. The message has the command |
| `has something else in it already` | the folder has files that aren't this server's, and it would have taken them away from whoever they belong to. Name a folder of its own, such as `/mnt/disk2/backup/diamondback` and not `/mnt/disk2` |
| `KEYS_FOLDER has no rotation-key, and this project had one` | the disk with the keys isn't there, or another folder stands in `.env`. Nothing new was made. If you mean to begin anew, and nobody ever had an account here: `docker compose down --volumes` |
| `DIAMONDBACK_HOSTNAME is .., and until now this server was ..` | a mistake in `.env`, or you mean it: [Another address](#another-address) |
| `BACKUP_FOLDER .. doesn't belong to the server's user`, or `is empty, and this server's backup was there` | the backup's disk isn't there. The server runs without it: [Backups](#backups) |
| `there is no room for a copy of them before that begins` | [an update](#an-update-and-the-way-back) needs room for a copy of the data. Make some, or do without the copy |
| `a way back to an older copy of the data has begun and isn't at its end` | the same command once more: `docker compose run --rm do back` |
| `can only be read` | the disk was mounted read-only, as after an error. Look at that first |
| `is empty, and this server has had data, or its keys are older than this folder. IS THE DISK THERE?` | after a restart the disk wasn't there, and Docker has put an empty folder in its place. Nothing has begun anew. Mount it, and `docker compose up -d`. If the data are lost, [restore](#a-restore) |
| `NO MORE THAN 20 WRITES TO A DIRECTORY GO OUT IN AN HOUR` (in the egress log) | many moves or sign-ups at once. Wait, or a larger `PLC_WRITES_AN_HOUR`. If you know of none, somebody else may be at it: [After a break-in](#after-a-break-in) |
| `NO MORE THAN 50 MAILS IN AN HOUR AND 200 IN A DAY GO OUT` | the same for mails: [Mail](#mail) |
| `it can't write down what goes out` | the disk with Docker's own folder is full or broken. Until that is over nobody signs up or moves, and no mail goes |
| `No space left on device`, or the server ends again and again on a full disk | it takes no uploads once less than `DIAMONDBACK_KEEP_FREE` is left, and goes on. But if something else has filled the disk to the last byte, it can't write and ends, and it can't start before there is room. Nothing that it has answered is lost. Make room, first of all by copies that you don't need, in `before` |
| `.. WITH A YUBIKEY CAN'T SIGN IN` | `DIAMONDBACK_YUBICO_ID` and `DIAMONDBACK_YUBICO_KEY` aren't in `.env` any more. Put them back, or get new ones: [YubiKeys](#yubikeys) |
| `.. got a new password from an older program, which knows nothing of keys` | the account's sessions, apps and app passwords end. Look at its address with `pds yubikey HANDLE`: [YubiKeys](#yubikeys) |
| `ACCOUNT .. HAS A YUBIKEY, AND SOMETHING OF IT CAN'T BE READ` | all others go on. Nobody gets in at this account until the server has started again and can read it: [BACKUPS.md](BACKUPS.md#when-the-server-cant-read-its-own-files) |
| `.. has a YubiKey, and an older program has changed the account`, or `.. has restored or renumbered these data` | nobody can tell who was signed in there, so the sessions and apps of that account end, and its app passwords too if somebody may have made one there. The line says which. Nothing else is wrong |
| `.. has a YubiKey, and .. of its app passwords were made after an older program had restored or renumbered these data` | the same, but its sessions had ended before. Its owner makes new app passwords |
| `account .. has a YubiKey, and what an older program has let in there can't be ended: ..` | the server doesn't start, as somebody might be let in who mustn't be. What stands behind it says why, mostly that the disk is full |
| `a YubiKey couldn't be checked by YubiCloud: ..` | what stands behind it says why: Yubico isn't there, or the ID and the key don't belong together |
| Posts don't show in Bluesky's app | the relay reads the server only after it was asked, and that is when something happens here for the first time. Post something, and look into `docker logs diamondback` for lines about crawling. A new server can take some minutes. And a relay that couldn't reach the server for some three minutes gives it up. The server asks it again by itself about 1, 5, 10, 20 and 40 minutes after its start, and after a long connection has ended. So wait ten minutes first. After that a post has it asked, if the last time was 20 minutes ago. **After some six starts within an hour it takes longer**: up to 20 minutes since the last time if somebody posts, and up to an hour if nobody does, as no relay gets more than a few requests in an hour. `curl "https://bsky.network/xrpc/com.atproto.sync.getHostStatus?hostname=pds.example.com"`, with your server's name, says `offline` if Bluesky's relay has given it up. Then ask it yourself, once: `curl -X POST -H 'Content-Type: application/json' -d '{"hostname":"pds.example.com"}' https://bsky.network/xrpc/com.atproto.sync.requestCrawl` |
| `up` waits for minutes | the server doesn't get ready. `docker logs diamondback` says what it waits for, or why it ends again and again |
| The app says that the handle is invalid | [Handles](#handles) |
| `THIS SERVER'S DATA ARE OLDER THAN ITS BACKUP` | somebody has put back a copy of the data: [BACKUPS.md](BACKUPS.md#going-back-on-purpose) |

**Three volumes of Docker's own** belong to the project, and `docker compose down` leaves them: `remembers` has the sum of the rotation key, `ledger` the times of the writes and mails that count for a limit, and `no-backup` nothing. `docker compose down --volumes` forgets them. It touches neither data nor keys, but afterwards a second rotation key would be made if the disk with the first one isn't there. So it is for a server that never had an account.

**If `diamondback-network` alone was started again**, the others hang in a network that isn't there any more: `docker compose restart`.

## What holds it

As much as `deploy/` has ([PUBLIC.md](PUBLIC.md#3-what-stands-around-the-server)), where one compose file can give it:

| | |
|---|---|
| Every container | a read-only system without a shell, no rights (capabilities), `no-new-privileges`, no port, limits for memory and processes |
| Server, proxy and cloudflared | users of their own that nobody else on the machine has: 10001, 10003 and 65532 |
| Server and proxy | `confine` around them: a list of the system calls that they may make, and Landlock, which leaves them their folders and ports |
| The fence | a firewall in their network. The server reaches the proxy and nobody else, the proxy port 443 and the mail server's and no address in your own network, and cloudflared only Cloudflare and the server |
| The proxy | lets out what the settings are there for. `docker logs diamondback-egress` begins with the list. It counts the writes to the directory and the mails in a volume that the server can't see, on the disk before each goes out, so nobody gets more by having it end. What waits for the bucket takes 256 MB of its memory at the most |

**What is less strict than in `deploy/`:**

- **All parts share one network**, so that the tunnel's address can be `localhost`. The fence tells them apart by their users. In `deploy/` each has a network of its own, and sockets lead from one to the other.
- **A server that ends again and again is started again and again**, for ever, a minute apart at last. In `deploy/` it stays down after five times, so that somebody looks. Here it comes back by itself, and whoever finds a request that ends it has as many tries as they like. `docker inspect -f '{{.RestartCount}}' diamondback` says how often that was.
- **Whoever has taken over the server** gets 20 writes to the directory in an hour and the mails of the limit, reads and writes the data, and reads the keys, as the server does. With `DIAMONDBACK_ANY_SERVICE` or `DIAMONDBACK_PULL` they can also send requests to any `/xrpc/` on the internet: 400 at a time, and nothing counts those. `last-start` and the copies in `before` are theirs to change, too: these are for mistakes and not against them.
- **The server may take all processors**, unless `CPUS` or `PROCESSORS` says otherwise.
- **Without Landlock** the server's process also reaches the two ports where cloudflared and `network` say how they are. Neither takes orders there.
- **`setup` and `network` begin as root**, the first with the right to give your folders to the server, and without a network, and the second with the right to change that one network. Both are small, read nothing from outside, and `network` gives its right back before anybody else starts.
- **The administrator's methods can be reached from outside**, with the password, which has 64 digits. In `deploy/` the tunnel closes them. Here you can do it with a rule in Cloudflare's dashboard ("Security", "Security rules", a custom rule that blocks). `pds` goes on working, `pds ask` too, as they don't come by the tunnel. We haven't tried this rule at Cloudflare:

      (http.request.uri.path contains "/xrpc/com.atproto.admin.") or (http.request.uri.path contains "/xrpc/com.atproto.server.createInviteCode") or (starts_with(http.request.uri.path, "/operator"))

- cloudflared is Cloudflare's own image, with Docker's walls and the fence, and without `confine`.
- What stands in `.env`, such as the bucket's secret key, is in the containers' environment, where whoever may use Docker can read it. They are root anyway. The four keys are files and in no environment.
- Nobody watches how much the data folder takes. `DIAMONDBACK_KEEP_FREE` and the limits for each account do that.
- There is no bound for what goes out through your line. In `deploy/` it is `UPLINK`.

**On a kernel that knows less.** Without Landlock, or with an old version of it, the server runs all the same, and so it does without the fence. Its log and `pds state` say so. Landlock is from Linux 5.13, and whole since 6.12.

## What of the proof is true here

With the program that has the proof, and in no other case. The theorem holds for a process whose machine and start are as [MEMORY-SAFETY.md](MEMORY-SAFETY.md#what-it-assumes-of-the-machine-and-of-the-start) lists. Of that list:

| | Here |
|---|---|
| The very file, unchanged, and nobody changes it while it runs | yes. The build compares its hash, `docker image inspect` shows it, and the system is read-only |
| No filter refuses a call that it can make | yes, with ours: `docker/build --proved` compares them. Docker's own was tried with version 29.10 |
| It isn't process 1, and gets no signal that would end it in a way the theorem doesn't know | yes, by `confine` |
| It can't open its own memory or a device | yes with Landlock. **Without Landlock** nothing holds it back but that it names no such file |
| The processor has what it needs | `setup` looks |
| The processor and the kernel are as the model says | **trust**. The model is of Linux 6.18. We ran it on 7.0 |
| Nobody freezes and thaws it, and nobody looks into it with a debugger or a profiler | **up to you**. So no `docker pause`, and no "Pause" on Unraid |

## Getting rid of a server with accounts on it

An account can leave only as long as its server is there. So in this order:

1. **Everybody moves away**, or says that they don't want their account any more. [MOVING.md](MOVING.md) works in both directions. Mail and `DIAMONDBACK_PLC_WRITES` have to be on until the last one has left.
2. Look who is still there, and wait some weeks. Whoever has left may want to come back for a picture:

   ```bash
   curl 'https://pds.example.com/xrpc/com.atproto.sync.listRepos?limit=1000'      # `active` is false for those who have left
   ```
3. Accounts that nobody wants: their owner deletes them in the app. Then the network hears of it.
4. `docker compose down`, and delete the tunnel in Cloudflare's dashboard.
5. **Keep `keys` and the last backup.** Each DID that was made here is in the directory for good, and `rotation-key` is what can still change it, for somebody who comes back after a year.

**If the server is just thrown away**, with its data, its keys and people on it: their DIDs name a server that isn't there, for ever, and nobody can sign in anywhere with them. Only whoever has a key of their own in their DID, and a copy of their data, can go on elsewhere. With the backup and the keys you can bring it all back.

**Don't use the name again** for another server that is to begin anew: relays remember the old one ([PUBLIC.md](PUBLIC.md#older-data-under-the-same-name-dont-put-them-back-without-reading-this)).

## If you come from cocoon

[cocoon](https://github.com/haileyok/cocoon) runs the same way, and most of its settings have a counterpart:

| cocoon | here |
|---|---|
| `COCOON_HOSTNAME`, `COCOON_CONTACT_EMAIL`, `COCOON_RELAYS` | `DIAMONDBACK_HOSTNAME`, `DIAMONDBACK_CONTACT_EMAIL`, `DIAMONDBACK_CRAWLERS` |
| `COCOON_SMTP_HOST`, `_PORT`, `_USER`, `_PASS`, `_EMAIL` | `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER`, `SMTP_PASSWORD`, `DIAMONDBACK_MAIL_FROM` |
| `COCOON_S3_BUCKET`, `_REGION`, `_ENDPOINT`, `_ACCESS_KEY`, `_SECRET_KEY` | `DIAMONDBACK_BACKUP_BUCKET`, a URL with both the endpoint and the bucket, and `DIAMONDBACK_BACKUP_REGION`, `_ACCESS_KEY`, `_SECRET_KEY`. Another bucket, or another `DIAMONDBACK_BACKUP_PREFIX` |
| `COCOON_S3_BLOBSTORE_ENABLED` | nothing: files are on the server's disk, and in the backup |
| `COCOON_FALLBACK_PROXY` | `DIAMONDBACK_APPVIEW` |
| `COCOON_ADMIN_PASSWORD`, `COCOON_SESSION_SECRET` | made by `setup` |

Both can run on one machine: neither knows of the other, as this one takes no port. Each needs a name and a tunnel of its own. **The keys and the data of the one are nothing for the other**: accounts go from one to the other by [moving](MOVING.md).
