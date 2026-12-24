# diamondback

An [atproto](https://atproto.com) Personal Data Server written in [Rattle](https://github.com/anthropics/rattle), a Rust-like language whose
contracts are checked by a proof assistant.

It does what a PDS does: accounts, repositories, blobs, the firehose, OAuth, moving accounts in and out. It links no C and no database. The HTTP server, the
storage engine, the hashes, the curves and the parsers are all here, in Rattle, and what comes out is one static binary of about 12 MB.

> [!WARNING]
> **This is an experiment. Don't put an account on it that you'd be sorry to lose.** Rattle is a research preview without a security audit, and says itself that it
> shouldn't be used for deployment. This server is days old, and has never carried real traffic. If you try it, turn on its [backups](docs/BACKUPS.md).

- [What works](#what-works)
- [What is proved, and what isn't](#what-is-proved-and-what-isnt)
- [How fast it is](#how-fast-it-is)
- [Getting started](#getting-started)
- [Settings](#settings)
- [Backups](#backups)
- [Putting it on the internet](#putting-it-on-the-internet)
- [How it's built](#how-its-built)
- [Tests](#tests)
- [Where to read on](#where-to-read-on)

## What works

All 112 methods of the reference PDS. We compare the two request by request, in 336 scenarios with 5,534 steps, and the only differences left are ones that we made on purpose.

| | |
|---|---|
| Accounts | sign-up with or without invite codes, sessions, app passwords, mails, deactivation and deletion |
| Records | create, put, delete, `applyWrites`, reads, lists, validation against lexicons |
| Blobs | uploads, reads, limits for each account |
| Sync | the firehose with backfill, `getRepo` and the other exports, asking relays to crawl |
| Identity | `did:plc` and `did:web`, handle changes, PLC operations, recovery keys, new signing keys, and moving all accounts to another address of the server |
| [Moving](docs/MOVING.md) | accounts in and out, with their repositories, blobs and preferences, by goat, by curl or by a web page |
| OAuth | any app, as in the reference, or only those that you name; permission sets; a page where people see which apps have access and end it |
| Spaces | records that only some may read, with members, syncers and credentials, and their move to another server. Off unless you turn it on |
| Other services | requests passed on to an AppView or a moderation service, service tokens |
| Backups | while it runs, encrypted, to a folder or an S3-compatible bucket, about a second behind; a restore to the newest moment or to any one of the last days |
| Administration | takedowns, invite codes, account changes, by password or by a moderation service |

**What's missing:**

- **TLS.** The server listens on loopback only. A reverse proxy or a tunnel in front has the certificate, and a small egress proxy, in Go, makes all outgoing requests.
- **Any system but Linux on x86-64.**

[docs/SURFACE.md](docs/SURFACE.md) says where we differ from the reference on purpose, and why.

## What is proved, and what isn't

### Memory safety, down to the machine code

Rattle's compiler gives a program a verdict only if its proof checker has accepted a proof about the very bytes of the file. For the whole server it says:

> For the program that we serve there is a machine-checked proof, down to its machine code, that nothing anybody sends it can make it read or write memory that isn't its own.

It doesn't say that the answers are right, or that the program never stops: a wrong index or an overflow still ends the process. It rests on things that people have to trust, such as
Rattle's proof checker, its model of the processor and of Linux, and what its library's contracts say. And it holds for one file, known by its SHA-256, not for any other build.
[docs/MEMORY-SAFETY.md](docs/MEMORY-SAFETY.md) has all of it.

### That the answers are right, in part

15 crates have proofs of what they promise: `encoding`, `hash`, `syntax`, `cbor`, `car`, `json`, `lexicon`, `mst`, `repo`, `token`, `password`, `http_wire`, `space`, `store` and `backup`, the last three in part. Three examples:

- Whoever follows an account through our firehose from its first commit on has exactly the account's records: none missing, none too many, each with its content.
- After a crash, the storage engine finds every group of writes that was synced, whole and in order. How a disk behaves in a crash is an assumption there, and is written down as one.
- An HTTP request's body ends where its head says, and nothing behind it is ever taken for a part of it. Request smuggling lives on the opposite.

### What isn't proved

- **Signatures.** Most of `curve` is proved. That a signature which we make passes a check of it isn't, as that takes the mathematics of the curves. Tests cover it, with vectors that others made.
- **`server`, `http`, `oauth`, `cipher` and `gzip`** have the proof about memory, and tests. Next to nothing is proved about what they do.
- **Much of `store` and `space`, and most of `backup`.** 342 of 892 functions have a contract in the first, 69 of 190 in the second, and 24 of 437 in the third: those that decide whether a restore may say that nothing is missing.

[docs/STATUS.md](docs/STATUS.md) says for each crate what is proved, what is only tested, and which faults and limits are known.

## How fast it is

CPU time for one request in microseconds, the median, measured on 2026-12-22. The cocoon in this table is a development version that isn't published yet:

| | reference PDS | [cocoon](https://github.com/haileyok/cocoon) | diamondback | less than the reference |
|---|---|---|---|---|
| `createRecord` | 6,109 | 587 | 168 | 36 times |
| `createRecord`, 16 clients at once | 4,055 | 452 | 99 | 41 times |
| `applyWrites` of 200 | 200,284 | 8,646 | 1,947 | 103 times |
| `getRecord` | 984 | 93 | 30 | 33 times |
| `listRecords` of 100 | 2,820 | 230 | 122 | 23 times |
| `getRepo`, once the data are in the account's files | 165,112 | 10,423 | 7,604 | 22 times |
| `getRepo`, all written within the last day | 165,112 | 10,423 | 19,372 | 8.5 times |
| `uploadBlob` of 1 MB | 5,069 | 3,727 | 3,965 | 1.3 times |

With 64 clients at once, one write for nine reads, the server answers some 130,000 requests a second on four cores, half of them within 0.2 ms.

`createSession` is only 1.8 times cheaper, as nearly all of it is password hashing, and an upload is mostly SHA-256. The export of an account that has just been written costs nearly twice what it costs cocoon.
[docs/PERFORMANCE.md](docs/PERFORMANCE.md) has the method, the ranges and the rest.

## Getting started

**On a machine with Docker, behind a Cloudflare tunnel**, it is an image, a file of settings and `docker compose up -d`: [docs/DOCKER.md](docs/DOCKER.md) goes from nothing to the first account, with mail, backups and moving in. By hand, and to make the program itself, it goes as follows.

You need Linux on x86-64, Python 3, Go 1.27 and a Rattle compiler. Rattle is built from its source by its own bootstrap, which took five hours here on a busy machine. We use its commit `3237c1496`.

**1. Build the server.** This takes half a minute:

```bash
export RATTLE_REPO=/path/to/rattle
python3 tools/rattle/compile.py $RATTLE_REPO/rattle/build/rattle --checked --link --optimize 3 --out /tmp/diamondback-build all
```

The program is `/tmp/diamondback-build/checked/diamondback.link`. It checks bounds and overflow at run time, and **no proof speaks of it**. It's for trying things out.

**2. Build and start the egress proxy.** All requests to other servers go through it:

```bash
(cd conformance && go build -o /tmp/diamondback-build/egress ./egress)
/tmp/diamondback-build/egress -listen 127.0.0.1:2584 &
```

**3. Make a folder and the secrets:**

```bash
umask 077
mkdir -p ~/diamondback/data && cd ~/diamondback
openssl rand -hex 32 > rotation-key
openssl rand -hex 32 > session-secret
openssl rand -hex 16 > admin-password
```

Keep a copy of `rotation-key` somewhere else. It controls the DIDs of all accounts that are made here.

**4. Start the server:**

```bash
export DIAMONDBACK_HOSTNAME=pds.example.com
export DIAMONDBACK_DATA=$PWD/data
export DIAMONDBACK_EGRESS=127.0.0.1:2584
export DIAMONDBACK_PLC_URL=https://plc.example.test
export DIAMONDBACK_ROTATION_KEY_FILE=$PWD/rotation-key
export DIAMONDBACK_SESSION_SECRET_FILE=$PWD/session-secret
export DIAMONDBACK_ADMIN_PASSWORD_FILE=$PWD/admin-password
/tmp/diamondback-build/checked/diamondback.link
```

**5. Ask it something,** from another terminal, and make an invite code:

```bash
curl http://127.0.0.1:2583/xrpc/_health
curl -u "admin:$(cat ~/diamondback/admin-password)" -H 'Content-Type: application/json' \
  -d '{"useCount":1}' http://127.0.0.1:2583/xrpc/com.atproto.server.createInviteCode
```

**Nobody can get a new DID yet, and that's on purpose.** A sign-up writes one into the PLC directory, where it stays for good. So the server does it only when you say so, with
`DIAMONDBACK_PLC_URL=https://plc.directory` and `DIAMONDBACK_PLC_WRITES=true`. For trying things out, use a directory of your own.

### A build with a proof

```bash
tools/rattle/build-proved COMMIT FOLDER     # 15 to 30 minutes, 8 GB of memory: the program, its SHA-256 and the verdict
tools/rattle/try-proved FOLDER OUT          # two hours: the tests of the whole server, on that very file
```

The same commit gives the same bytes each time.

## Settings

All are environment variables that start with `DIAMONDBACK_`. A mistake in one stops the program at its start, and so does a name that it doesn't know.

**Needed**

| | |
|---|---|
| `HOSTNAME` | the server's public name, such as `pds.example.com` |
| `DATA` | the folder for everything that it keeps. Nobody else may be able to look into it |
| `EGRESS` | the egress proxy, on loopback |
| `PLC_URL` | the PLC directory |
| `ROTATION_KEY` | a secp256k1 key as 64 hex digits, or a key of either curve as `goat key generate` prints it. It signs PLC operations |
| `SESSION_SECRET` | at least 32 bytes. With another one all sessions end |
| `ADMIN_PASSWORD` | for the admin methods |

The last three can come from a file instead: `ROTATION_KEY_FILE` and so on. So can `ROTATION_KEYS_BEFORE`, `BACKUP_KEY`, `BACKUP_SECRET_KEY` and `YUBICO_KEY`.

**Who may do what**

| | Default | |
|---|---|---|
| `PLC_WRITES` | `false` | whether anything may be written to the PLC directory. Without it nobody gets a new `did:plc` |
| `INVITE_REQUIRED` | `true` | whether a sign-up needs a code |
| `AGENT_PRINCIPALS` | | accounts here, by their DIDs with commas between them, that may make accounts for automated agents of their own, without a code. Each of these says in its DID whose agent it is. Without any nobody can. **Take it and the next one out before you go back to a program that doesn't know them**, or it won't start |
| `AGENTS_PER_HOUR` | 120 | how many of these each of them may make in an hour. For good: the directory forgets none |
| `OAUTH` | `false` | `true` lets in any app. A list of `client_id`s, with spaces between them, lets in only those |
| `OAUTH_REFUSED` | | apps that may not sign in, whatever `OAUTH` says |
| `SPACES` | `false` | whether accounts can have spaces: places for records that only some may read. This server then asks other servers for keys and tells them of writes there. If it is turned off again, nobody can read what is in spaces here, their own accounts included, and nothing is lost: turned on once more, everything is there again. New, and nobody from outside this project has looked at it yet |
| `YUBICO_ID`, `YUBICO_KEY` | | from [Yubico](https://upgrade.yubico.com/getapikey/), for people who want to sign in with a YubiKey. They add it at `/account/yubikeys`, and then their password alone lets nobody in. Without both there are no YubiKeys. **Once somebody has one, don't take these away**, or they can't sign in. The egress proxy has to let `GET https://api.yubico.com/wsapi/2.0/verify?` out |
| `PULL` | `false` | whether an account that moves here can have this server fetch its records and pictures from the server that has them, instead of sending them itself. Its owner says when, and its DID says where from. The way there goes through the egress proxy, which has to let such requests out |
| `RATE_LIMITS` | `true` | whether clients are limited |
| `LOOKUPS_ACCOUNTS_ONLY` | `false` | whether records and handles from elsewhere are looked up only for people who are signed in. Good for a public server |
| `ANY_SERVICE` | `false` | whether an `atproto-proxy` header may name any service, and not only those below |

**Other services**

| | |
|---|---|
| `APPVIEW` | the AppView, by its DID. It gets the methods that aren't ours |
| `APPVIEW_IMAGES` | where the AppView has our pictures, with a `%s` each for the style, the DID and the CID |
| `CRAWLERS` | relays that are asked to read our firehose, with commas between them |
| `MODERATION`, `REPORTS` | the service that may take things down here, and the one that gets reports |
| `MAIL_FROM` | the sender of mails. Without it none are sent. The egress proxy is told the mail server |
| `RECOVERY_KEY` | a `did:key` that stands before ours in new DIDs, for a key that you keep elsewhere |
| `HOSTNAMES_BEFORE` | names that the server had before, with commas between them. With them [all accounts can be moved to the new name](docs/PUBLIC.md#the-same-accounts-at-another-address) |
| `ROTATION_KEYS_BEFORE` | rotation keys from before, which sign for DIDs that don't know the new one yet |

**Backups**, which are off without one of the first two

| | Default | |
|---|---|---|
| `BACKUP_BUCKET`, `BACKUP_FOLDER` | | where they go: a bucket's URL, and a folder on another disk |
| `BACKUP_KEY` | | 64 hex digits that encrypt them. **Without it nobody can read them, you neither** |
| `BACKUP_PREFIX`, `BACKUP_REGION`, `BACKUP_ACCESS_KEY`, `BACKUP_SECRET_KEY` | region `us-east-1` | for the bucket |
| `BACKUP_EVERY`, `BACKUP_KEEP` | 1 (10 with `BACKUP_DELETES=false`), 14 | seconds between two pieces of the log, and days for which each moment can be gone back to |
| `BACKUP_DELETES`, `BACKUP_RATE`, `BACKUP_ANNOUNCE`, `BACKUP_LET_GO` | `true`, no limit, 15000, none | whether the server removes old objects; bytes a second for files and blobs; events a day about accounts after a restore; damaged accounts that may stay as they are |

**Limits, and the rest**

| | Default | |
|---|---|---|
| `LISTEN` | `127.0.0.1:2583` | has to be on loopback |
| `CLIENT_HEADER` | | the header in which the proxy in front names the client, such as `CF-Connecting-IP`. **Set it behind a proxy,** or all visitors together have the limits of one |
| `BLOB_LIMIT` | 5 MB | the largest upload, in bytes. A video in a post may have 300 MB, so set `300000000` if people come here from Bluesky's servers, and `ACCOUNT_BLOBS` with it: an account may upload 1,000 files a day, whatever their size. Of files over 8 MB an account sends two at a time, and up to eight more wait for 25 s. An upload that comes packed may have 8 MB unpacked, whatever this says. **Only with the commit "uploadBlob: what comes packed is unpacked no further than 8 MiB" (2026-12-22) or a later one:** before it, a few small packed uploads can end the server if this is much more than 8 MB |
| `ACCOUNT_BLOBS` | no limit | bytes of blobs for one account |
| `ACCOUNT_DATA` | a twenty-fifth of the disk, from 500 MB to 10 GB | bytes on the disk for one account's records and settings, beside its blobs. 1 GB is some 1.8 million records. An import, and the file that it comes from, may have no more either, and may take four times as much for a moment. An account that has more keeps it, and can write nothing new |
| `FILES_MEMORY` | 256 MB | memory for what the server knows of the accounts' files that it has open. Besides, an import of a repository takes 200 MB at the most, or 240 for a million records, and all that come at once 600 MB, whatever is in them |
| `KEEP_FREE` | 1 GB | uploads and imports are refused when the disk would have less left |
| `PASS_LIMIT` | 10 MB | the longest body that is passed on |
| `CONNECTIONS`, `CLIENT_CONNECTIONS` | | how many connections in all, and for one client |
| `LOOPS` | one per core, 8 at most | event loops |
| `HANDLE_DOMAINS` | below the host's name | where people get a handle |
| `DID` | `did:web:` and the host's name | the server's own DID |
| `DID_DOC_IN_SESSIONS` | `false` | whether session methods also give the DID document |
| `PLC_OPERATIONS_AN_HOUR` | | how many operations whatever is in front of the server lets out to it in an hour, such as the egress proxy of `deploy/`. Only to say how long a round through all accounts takes |
| `END_DIDS` | | DIDs that an interrupted sign-up left behind and that are to be ended for good. Read [crates/server/DESIGN.md](crates/server/DESIGN.md) first |
| `CONTACT_EMAIL`, `PRIVACY_URL`, `TERMS_URL` | | for `describeServer` |

## Backups

```bash
export DIAMONDBACK_BACKUP_BUCKET=https://s3.eu-central-1.amazonaws.com/my-bucket DIAMONDBACK_BACKUP_REGION=eu-central-1
export DIAMONDBACK_BACKUP_ACCESS_KEY=... DIAMONDBACK_BACKUP_SECRET_KEY_FILE=... DIAMONDBACK_BACKUP_KEY_FILE=$PWD/backup-key
diamondback.link                                  # the server, which says when the first backup is whole, and follows from there on
diamondback.link check-backup --within 10         # from anywhere: could it be restored now?
diamondback.link restore ~/diamondback/data       # makes a data folder, and says what is missing
```

The log goes out once a second, an account's files before the log names them, and each blob once. All of it is encrypted with a key that isn't in the bucket. **Keep that key, the rotation key and the session secret somewhere else.** [docs/BACKUPS.md](docs/BACKUPS.md) has all of it, and a drill.

## Putting it on the internet

With `docker/` that is a compose project of one's own: [docs/DOCKER.md](docs/DOCKER.md). It is for a server that stays, on a domain of yours.

`deploy/` has a sandbox for a public server: containers without privileges or a writable system, a filter for system calls, a firewall around the egress proxy, a Cloudflare tunnel in
front, and updates that can be taken back. Read [docs/PUBLIC.md](docs/PUBLIC.md) before you use it, above all what it says can't be undone.

```bash
deploy/check-all                 # the whole list, on the images that will run. An hour or more
deploy/quick open                # a public server under a throwaway name that Cloudflare gives away
deploy/quick state
deploy/quick apps --let any      # OAuth for any app. `apps --stop all` ends it
deploy/quick plc --write FILE    # whoever has an invite code gets a did:plc in the real directory, FOR GOOD. FILE is a copy of its secrets. `plc --stop` ends it
deploy/quick connect FILE        # Bluesky's app works with it, and its posts show there. FILE names the AppView and the relay. `connect --stop` ends it
deploy/quick update BUILD        # another build under the same name, with the same data
deploy/quick back                # what taking that back would lose, and how to do it
deploy/quick end
```

A throwaway name is gone when its tunnel ends, so also when the machine restarts. Accounts that should last need a name of your own.

## How it's built

**Storage.** One append-only log, in which a repository's commit is also its firehose event. All commits that are waiting get synced together, and nobody gets an answer before their write is on disk.
A second thread writes each account's data into at most two files of its own. [crates/store/DESIGN.md](crates/store/DESIGN.md) has the format, what happens in a crash, and what is proved about it.

**Serving.** A few event loops with `epoll`, which never wait for a disk. What needs one goes to a worker thread.

**Two kinds of code.** Plain Rattle has no bounds checks at run time: a proof has to show that they aren't needed. Its Rust dialect has the checks, and panics. In the program that we serve,
only `encoding` goes without them.

| Crates | |
|---|---|
| `encoding`, `hash`, `cipher`, `curve`, `password`, `gzip` | encodings, SHA-2, ChaCha20-Poly1305, secp256k1 and P-256, scrypt, compression |
| `cbor`, `json`, `car`, `syntax`, `lexicon` | the data formats, and the grammar and schemas of atproto |
| `mst`, `repo`, `token`, `oauth`, `space` | the search tree, commits, JWTs, and the parts of OAuth and of permissioned spaces that need no server |
| `store`, `backup` | the storage engine, and its copy elsewhere |
| `http_wire`, `http` | HTTP/1.1 and WebSockets: the parsing, and the event loops |
| `server`, `diamondback`, `say` | the XRPC methods, the program and its settings, and the log |

That is about 101,000 lines of Rattle, some of them tests, and 164,000 lines of specifications and proofs in AnTT, Rattle's proof assistant.

```
crates/        the server. Each crate has src/, and most have specs/ (what is promised) and proofs/
conformance/   the comparison with the reference PDS, and the egress proxy
deploy/        the sandbox for a public server
docker/        the compose project, and what makes its image
docs/          see below
tools/         building, proving, and the tests that need a whole server
vectors/       test files that other implementations made
```

## Tests

| | |
|---|---|
| `tools/rig/check-all.sh` | every crate's own tests |
| `conformance/run.sh diff SERVER` | the same requests to the reference and to us, and every difference |
| `tools/surface/life.py` | one account's whole life, with the server killed between the scenes |
| `tools/surface/dids.py` | DIDs, handles and keys against the PLC directory's own server, while accounts move to another address and get other keys, with kills in between |
| `tools/moves/run.py` | accounts move between this server and the reference with goat, with the commands of docs/MOVING.md, with the script of Bluesky's documentation and with web tools, while somebody follows them through a relay |
| `tools/reference-tests/run.py` | the reference's own tests, asked of this server |
| `tools/oauth/library.py`, `browser.py` | sign-ins with the reference's own client library, and in a real browser |
| `tools/rig/crash.py` | kills at random moments under load, and whether anything that was confirmed is lost |
| `tools/backup/kills.py` | kills under load, a restore after each, and whether anything that was confirmed before the restored moment is missing or wrong |
| `docker/rehearsal/rehearse.py` | the compose project from an empty folder on, with the real cloudflared: sign-ups, mail, moves in and out, restarts, updates, restores, somebody in the server's place, other keys, another address, and each mistake in its settings that is easy to make |
| `tools/net/attack/` | hostile clients: slow ones, half-sent requests, floods, random bytes |
| `tools/rattle/prove.py CRATE` | the proofs of a crate |

A test is only as good as what it notices. So we planted hundreds of faults in the code on purpose, to see whether a test fails. The documents name those that nothing noticed.

## Where to read on

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the decisions, the crates and what each one promises
- [docs/STATUS.md](docs/STATUS.md): what is written, tested and proved, crate by crate, with nothing rounded up
- [docs/MEMORY-SAFETY.md](docs/MEMORY-SAFETY.md): the proof about memory, and what it rests on
- [docs/SURFACE.md](docs/SURFACE.md): each endpoint, and where we differ from others
- [docs/PERFORMANCE.md](docs/PERFORMANCE.md): the measurements
- [docs/MOVING.md](docs/MOVING.md): bringing an account here and taking one away, step by step
- [docs/DOCKER.md](docs/DOCKER.md): running it at home with docker compose and a Cloudflare tunnel
- [docs/PUBLIC.md](docs/PUBLIC.md): running it where strangers can reach it
- [docs/BACKUPS.md](docs/BACKUPS.md): setting up a backup, watching it, restoring, and a drill
- [docs/INTERFACES.md](docs/INTERFACES.md) and [docs/WORKING.md](docs/WORKING.md): for whoever works on it
- [crates/server/OAUTH.md](crates/server/OAUTH.md) and the `DESIGN.md` of `server`, `store`, `backup` and `http`: why each part is as it is

diamondback is a sibling of [cocoon](https://github.com/haileyok/cocoon), a PDS in Go. Its performance lessons and its comparison with the reference come from there. The code here was written
by Claude agents.

## License

[MIT](LICENSE), but for what comes from other projects: [THIRD-PARTY.md](THIRD-PARTY.md) says what that is and under which license. The largest part of it is in `crates/gzip`, which has code of Rattle's under Apache-2.0.
