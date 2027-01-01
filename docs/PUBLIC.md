# Putting the server on the internet

`deploy/` runs the server in a sandbox, behind a Cloudflare tunnel, on a machine that does other things too. This says what to decide and to check before that, what the sandbox holds back and what it
doesn't, how to run it, and what can never be undone. **Until every line of section 2 has passed on the very build that will be served, the answer is no.**

**For a server at home that stays, on a domain of yours, there is a shorter way:** the compose project of [DOCKER.md](DOCKER.md). It has most of what follows, and says what it lacks. This page is about `deploy/`, with which there are two ways:

- **A quick tunnel** (`deploy/quick`): Cloudflare gives away a name such as `four-random-words-here.trycloudflare.com`, without an account, for as long as the tunnel runs. **An instance is over when
  its tunnel is**: everything stops, and nobody gets that name again. `deploy/quick again` goes on with the same data under another one, and DIDs in the directory can follow it there (section 11). That
  is for tries, and for nobody who can't do without their account for a while.
- **A named tunnel** (`deploy/start`, then `deploy/tunnel-up`), on a domain of your own. That can stay. It has a list of its own at the end of section 2.

**What you need:** Linux 6.12 or later on x86-64 (Landlock, version 6), a rootless Docker, Go 1.27, Node, Python 3, `nft`, `jq`, `dig` and `strace`, and a compiler (section 8). The checks also want
the reference PDS, cocoon, whose conformance harness they use, and indigo, whose relay they use: `tools/paths.sh` says where they look for the first two, and `INDIGO` names the third (`indigo` beside
this checkout). Nothing needs sudo.

All commands run as the usual user, in the checkout that is to be served. `DIAMONDBACK_STATE` names the folder with the settings, the last build and what the checks have said. Before the first build:

    export DIAMONDBACK_STATE=~/somewhere/state
    mkdir -p $DIAMONDBACK_STATE && cp deploy/settings.example $DIAMONDBACK_STATE/settings     # it explains each of them. The limits on the disk have to fit yours

`GENTLY="taskset -c 0-7 nice -n 19"` in the environment puts these words before the heavy commands, for a machine on which others work.

## 1. What to decide first

| | |
|---|---|
| The hostname | It is in each account's public record, so another one later means a change of each of these (section 11). A quick tunnel's is Cloudflare's choice, and gone with the tunnel |
| Whether your address may show | The tunnel hides it from visitors. But the server also asks others: whoever sends it a handle or a did:web of their own sees the address that the question comes from. With OAuth, or without `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY`, that needs no login (section 10). `deploy/quick` sets that one |
| **Whether accounts get an entry in the PLC directory** | **Nobody can ever remove one.** Off by default. Section 6 has what can't be undone, and section 11 how it is turned on |
| Whether a relay may be asked to come, and requests may go on to an AppView | Without the first nobody sees the posts elsewhere, and without the second Bluesky's app doesn't work with this server. Off by default. Section 9 is for a trial with one account, section 12 for an instance with people on it |
| Whether people may sign in to apps by OAuth, and to which | Off by default. With "any", as the reference has it, strangers can have the server ask any public host (section 10) |
| Where the backups go, and who keeps the copy of the secrets | There is none unless you name a bucket or a folder. Without one everybody's records are gone with this disk, and so are the keys of the did:plc accounts. [BACKUPS.md](BACKUPS.md) has it, "With `deploy/`". The first restore should be a drill |
| Who gets an invite code | `tunnel-up` insists on them. Section 3 says how much of the disk each account can take |

## 2. Go or no-go

Every line has to be run and seen to pass, on the commit and the build that will be served. `deploy/check-all` runs lines 1 to 17h one after the other in about an hour, in sandboxes of their own with
new data, and `deploy/quick open` and `deploy/quick update` refuse unless it has passed on that very build. So build first, from a checkout in which everything is committed:

    deploy/build                    # or PROVED=FOLDER deploy/build, section 8
    deploy/check-all

A line that failed because somebody else had its port or its name is run once more after 90 s, and says so. If a line fails through a mistake in its script, and the build has no part in it, mend and
commit the script, and `deploy/check-all --again LINE` runs that line alone. The failure stays written down, with its output, and beside it stands how the line went later and with which commit of the
scripts (`checks/again`). For everything else there is no second try: then the whole list runs again.

Nothing in the list opens a tunnel. Line 12 asks for `https://example.com/`, a name server and `localtest.me`, and for its controls it wants something that answers at port 22 of this machine's own
address and at port 80 of the router.

| | What has to hold | Command | It ends with |
|---|---|---|---|
| 1 | The build has no stand-in: the real program, driver and store | `deploy/build` | `== TAG has no stand-ins, and all of it is committed`, and the tag |
| 1b | No function has a name twice in what one of the scripts runs, as then one of the two isn't the one that is called | `deploy/check-names` | `no name is made twice` |
| 2 | Accounts that are deactivated, taken down or deleted aren't served any more: 23 scenarios, against the reference | `deploy/check-conformance` | `23 of 23 pass` |
| 3 | **What was answered with a 200 is kept.** Accounts, records and blobs survive a kill -9 in the middle of writes, and a restart | `deploy/check-server --only survive` | `all passed` |
| 3b | The same, for many kills at random moments, during starts and stops too, with the firehose and the exports compared | `tools/rig/crash.py --rounds 20 --binary $DIAMONDBACK_STATE/context/diamondback` | `nothing was wrong`, exit status 0 |
| 4 | No upload hangs: 100 of 20 MB from six visitors, and 100 of 5 MB from one | `deploy/check-server --only uploads` | `all passed` |
| 5 | Unfinished requests can't take all memory: 4,000 clients with 1 MB each | `deploy/check-server --only memory` | `all passed` |
| 5b | The same in the sandbox itself, where memory has a limit and the kernel's buffers count: 1,300 who take nothing of a large answer that has begun, and 4,000 unfinished requests, one visitor and then many. Nothing is killed, and others are served | `deploy/check-server --only sandbox` | `all passed` |
| 5c | A disk that fills up refuses uploads before it ends the server, and so does an account whose blobs take all that they may; records are still written | `deploy/check-server --only room` | `all passed` |
| 6 | No check takes quadratic time: a query of 1,000 pairs, a language tag of 900 KB | `deploy/check-server --only query,language` | `all passed` |
| 7 | The server accepts again after its descriptors ran out | `deploy/check-server --only descriptors` | `all passed` |
| 8 | Eight slow readers of the largest answers don't keep others waiting, through the relay and a stand-in for cloudflared, which gives all of them one peer address | `deploy/check-server --only slow` | `all passed` |
| 9 | Limits count each visitor and not the tunnel, as `CF-Connecting-IP` names him. What he writes into that header or into six others changes nothing, for him or for whom he names; an IPv6 network is one visitor; and whom the tunnel doesn't name gets a 400 | `deploy/check-server --only visitors` | `all passed` |
| 10 | 50 sign-ups at once, with an invite code that has one use left, publish one DID in the test directory | `deploy/check-server --only signups` | `all passed` |
| 11 | A test notices if a connection could get another one's answer (http's slot generation) | `deploy/check-slot` | `pass  without the generation these fail each time: ...` |
| 12 | Who takes over the server's process gets nowhere: each attempt fails in the sandbox and succeeds outside it | `deploy/attack` | `... as they have to be, 0 not` |
| 13 | A started sandbox has all those walls | `deploy/check-walls` | `every wall stands` |
| 14 | Programs, answers and logs show no path, name, address or secret of yours. The names are those of the user and the machine, and git's (`deploy/unwanted.sh`) | `deploy/check-answers` (`deploy/build` runs `check-binaries` itself) | `no secret in docker inspect, the logs, the image or the answers`, exit 0 |
| 15 | Nothing can be written to the real PLC directory, unless the settings say so (`PLC_WRITES`, section 11), by three walls: `start` takes no real directory, the server refuses a sign-up that needs a DID and sends nothing, and the egress proxy refuses it. And no relay is asked to come, by two: `start` refuses `DIAMONDBACK_CRAWLERS`, however the settings say it, and the egress proxy refuses every `requestCrawl` that none of its rules names | `deploy/check-plc` | `as the settings say: PLC_WRITES=no, and no relay is asked to come` |
| 16 | The filter of system calls refuses nothing that the server needs | `deploy/measure --during deploy/check-conformance ""`, and 16b the same with `deploy/check-server --only survive,uploads` | `seen but not allowed: none` |
| 17 | A named tunnel's rules: administration isn't reachable from outside | `deploy/tunnel-up --check` | `the tunnel's rules are right` |
| 17b | **The quick tunnel**, with the real cloudflared, and `deploy/edge` where Cloudflare would be: administration can't be reached through it, even with the right password; other names get a 404; one visitor can't take all 200 places of a quick tunnel; no log has the query of a request that failed; a silent firehose stays open; when cloudflared ends or finds no Cloudflare, or the watcher itself ends, all stops and no credentials are left, and `deploy/guard` sees to it when the watcher is killed or hangs; a server that ends six times stays down, and the instance's log says so; and the next instance has another name and other secrets | `deploy/check-quick --only tunnel` | `all passed` |
| 17c | **The first account**, without the PLC directory, on that same way: it is made, active and can write; the server asked for the name's two files and nothing else; 190 slow readers of a blob don't keep others waiting; and neither do eight downloads on a slow uplink | `deploy/check-quick --only account` | `all passed` |
| 17d | **An update of a quick tunnel's instance** (section 5), on that same way, while others write, read and follow the firehose: each request is answered, but for the 502 that section 5 has as known; nothing that was acknowledged is lost; no write that failed was done all the same; the reader misses no commit. The same if the new server can't be started, ends, never answers or destroys the data, if the copy fails, and if the update is killed at each of its steps, or whoever finishes it is killed too | `deploy/check-update` | `all passed` |
| 17e | Signing in by OAuth with any app, on a connected instance and on one that isn't (section 10). Nobody is asked at the directory, the AppView, the relay or this home's own address because of an app, `quick apps` stops one while the instance is open, and no token is in a log | `deploy/check-connected --only apps` | `all passed` |
| 17f | **What strangers can do with the way out**, on the egress proxy as it runs, behind its real fence, with an internet of its own at the other end of a cable. No name leads to this home's own address or a private one; 600 requests at once for a host whose addresses don't answer take 400 places and no more, and the AppView is asked meanwhile as ever. If the proxy were taken over, the fence alone keeps it from all that isn't port 443 of a public address | `deploy/check-fence` | `all passed` |
| 17g | **Accounts with a DID in the directory**, on an instance that isn't connected and lets in any app, against the reference's own directory server (section 11): nobody without a code causes an entry, the first entry is what the reference would have written, and no script lets go of a key of these DIDs before somebody has named them, also if a command is killed or the disk is full | `deploy/check-connected --only writes` | `all passed` |
| 17h | **An instance that is open is connected to an AppView and a relay, and taken back** (section 12), with people whose DIDs are in the directory: Bluesky's app gets what it asks for, everybody stays signed in, strangers can have nobody asked, and `--stop` brings back what was. The AppView is asked 600 times in five minutes for one account at most, and 1,200 for all who ask a lot | `deploy/check-connected --only joins` | `all passed` |
| 17i | **An instance whose tunnel has ended comes back under another name** (section 11), on that same way, with a relay and an AppView: nothing goes to the directory before the operator says so, then each DID gets one operation with the new address, and what people write there shows in the AppView after what they wrote before. The same instance gets another rotation key, and all DIDs name it after a round. Also with a newer build, and after an end in the middle of an update | `deploy/check-connected --only again` | `all passed` |
| 17j | **An instance with a backup comes back once its whole machine is gone** ([BACKUPS.md](BACKUPS.md)), on that same way: only the copy of the secrets and the bucket are left, the name is another one, and everybody has their account, records, pictures and session. Without the backup's key nothing comes back, with another rotation key it says so, and nobody else gets to the bucket's address through the egress proxy | `deploy/check-connected --only restored` | `all passed` |

`deploy/check-server --reference` asks the reference PDS the same questions, as a control. It passes lines 4 to 8.

**Then open it.** Each `deploy/quick open` and `deploy/first-account` without `EDGE_STANDIN` in the environment makes a real tunnel.

| | What | Command | It ends with |
|---|---|---|---|
| 20 | Open. A line that has failed and that you have decided to live with has to be named: `--despite 2` | `deploy/quick open` | `open: https://NAME`. It starts the server, checks lines 13 and 17 on this very instance, and only then lets cloudflared connect |
| 20a | The guard, in a window of its own, until the instance is over | `deploy/guard` | nothing while all is well, and at the end `over (WHY), and nothing of NAME runs` |
| 20b | The server that runs may not write to the directory | `$(deploy/quick env) deploy/check-plc` | `as the settings say: PLC_WRITES=no, and no relay is asked to come` |

The rest can only be seen from outside, in the first minutes, from another network than the server's (a phone's). One that fails: `deploy/quick end`.

| | What has to hold | Command | It prints |
|---|---|---|---|
| 21 | It answers. The first request may take some seconds, until the name is known everywhere | `curl -i https://NAME/xrpc/_health`, and `.../xrpc/com.atproto.server.describeServer` | 200 and the version; 200 and `did:web:NAME`. A 400 for the second means that `CF-Connecting-IP` doesn't come through |
| 22 | Administration doesn't | `curl -i https://NAME/xrpc/com.atproto.admin.getAccountInfo`, and the same for `https://NAME/operator` | 404 without a body, both |
| 23 | The name shows Cloudflare's addresses only | `dig +short NAME A; dig +short NAME AAAA` | none of yours |
| 24 | Limits count visitors and not the tunnel: use one up from one network. That shuts this network out for five minutes | `for i in $(seq 3100); do curl -so /dev/null -w '%{http_code}\n' https://NAME/xrpc/com.atproto.server.describeServer; done \| sort \| uniq -c`, then once from another network | 429 at the end, and 200 from the other |
| 24b | Nobody can name himself: twice as it is, and then with a made-up address | `curl -sD- -o /dev/null https://NAME/xrpc/com.atproto.server.describeServer \| grep -i -e HTTP -e ratelimit-remaining`, and then with `-H 'CF-Connecting-IP: 203.0.113.9'` | a number, one less, and then Cloudflare's 403 (error 1000), a 400, or again one less. Not 2999 |
| 25 | A firehose that nobody writes to stays open for ten minutes | any WebSocket client on `wss://NAME/xrpc/com.atproto.sync.subscribeRepos` | no close |
| 26 | The first account | `deploy/first-account` | `did:web:NAME2 is active, and its handle is NAME2`. Handle and password are in `$DIAMONDBACK_STATE/diamondback-quick/account`. NAME2 is a second name of Cloudflare's. **It may take two or three minutes**, as Cloudflare answers 404 for a new name at first. If it was cut off, the same command goes on from there |
| 27 | A slow reader through the real tunnel (section 7): upload a blob of 5 MB, and take it with 8 times `curl --limit-rate 1k` | `curl -w '%{time_total}\n' -so /dev/null https://NAME/xrpc/com.atproto.server.describeServer` meanwhile | less than 1 s. If it's more, `UPLINK` is larger than what the uplink takes |
| 28 | How it is | `deploy/quick state` | the name, `1 connections with Cloudflare`, and what has happened |
| 29 | Everything stops | `deploy/quick end`, then line 21 again | `stopped in ... ms`, then an error page of Cloudflare's (530, error 1033). `deploy/quick forget` deletes data, secrets and logs |

**With a named tunnel** lines 1 to 17 stay, and these come instead of 17b, 17c and 20 to 20b:

- *The hostname.* Best is a domain used for nothing else, with the server at its apex: `example.com`, handles `name.example.com`. With `pds.example.com` the handles have to be beside it
  (`HANDLES=*.example.com`), as Cloudflare's free certificate isn't valid for `name.pds.example.com`.
- *The tunnel*, in your account at Cloudflare: DNS entries for the hostname and for `*.` below it, the zone's settings from section 7, and its credentials file (JSON).
- 18: `HOSTNAME_PUBLIC`, `HANDLES`, `TUNNEL_ID`, `TUNNEL_CREDENTIALS` and the `PLC_` ones are right in the settings, and `SERVER_ENV` has `DIAMONDBACK_ACCOUNT_BLOBS=2000000000` and
  `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true`, which only `deploy/quick` sets by itself. After `deploy/start` lines 13, 14, 15 and 17 are run again on what runs.
- 19: a copy of the secrets on another disk, before the first account (section 5): `deploy/backup-secrets FILE` ends with `3 secrets: rotation-key session-secret admin-password`, or 4 or 5 with a backup.
- `deploy/tunnel-up` puts it on the internet. Then 21 to 25, 27, and `curl -i https://anything.HOSTNAME/.well-known/atproto-did`: 404 `User not found`, and no TLS error.

OAuth, a directory and an AppView have scripts of their own for a quick tunnel's instance only (`quick apps`, `plc` and `connect`, sections 10 to 12). Those of a named one go by the same settings:
`OAUTH_APPS`, and `PLC_URL` with `PLC_WRITES`. **`CONNECTED=yes` is refused there**, so a named tunnel's server can't be connected to an AppView or a relay with these scripts yet.

## 3. What stands around the server

    internet -- Cloudflare -- cloudflared, door -- unix socket -- relay -- 127.0.0.1:2583  server  127.0.0.1:2584 -- relay -- unix socket -- egress proxy -- internet
                              own network                        \_______ a network with loopback only _______/                             own network
                              fence: DNS and Cloudflare's                                                                                   fence: DNS and port 443,
                              tunnel addresses only                                                                                         no private address

Five containers of the rootless Docker, each with a user that is nobody on this machine, no rights (capabilities), no new privileges, a read-only root, no published port and no folder of the machine.
The images are never pushed: their names have a registry that can't exist. The server has besides:

- a network without any interface but loopback, so there is no route to the machine, its network, other containers or the internet;
- `confine` around it: a list of allowed system calls that was measured, Landlock (its volume, two ports, nothing else, no signals to others), and a watch on the disk;
- limits, all in the settings: 6 GB of memory without swap, 4 CPUs' time, 256 threads, 16,384 descriptors, 50 GB of data in at most 2,000,000 files, 8 GB per file, and 500 GB of the disk that stay
  free, with places for 50,000,000 files: an empty file has no bytes, and when the places are gone nobody on this machine can make one. An empty server takes about 200 MB, as the store takes its log's
  files at once.

A bug that eats one of these ends or slows this process alone, and Docker starts it again: **five times in the container's whole life**, however long it ran in between. After that it stays down until
somebody has looked: `docker logs NAME-server` says why it ended, and `docker start NAME-server` starts it and counts from 0 again. So whoever finds a request that ends the process can keep the server
down by sending it six times. None is known.

The door is a second program in cloudflared's network, which passes on `127.0.0.1:8080` to the server's socket and shares out the uplink. The relay, the door and the egress proxy have 2 GB each,
cloudflared 3 GB, and each 2 CPUs. **Docker starts none of these again.** If one ends, nobody reaches the server any more, or it can't ask anybody. `deploy/quick` watches them: without cloudflared,
the door or the relay a quick tunnel's instance is over, and it stops all. With a named tunnel `docker ps -a --filter name=diamondback` shows it, and `deploy/stop && deploy/start --public` brings them
back. If Docker doesn't answer, nobody knows what runs: `stop` and `end` then fail and say so, and nothing counts as over.

**If the egress proxy ends, the server goes on without it.** Who reads, writes, signs in with a password or follows the firehose notices nothing. What the server would have to ask others for fails
until there is a proxy again: the AppView's methods, a record or a handle that isn't here, the directory, an app's document. The instance's log and `quick state` say that it `HAS ENDED`, and
**`deploy/quick mend` makes a new one** within seconds. Nothing does that by itself, so that somebody looks first why it ended (`docker logs NAME-egress`).

`deploy/first-account` adds a second tunnel with a door of its own, to a program that serves two small files from a volume of its own, and has no network. The server isn't reachable through it, and it
can't reach the server.

**The egress proxy** takes https only, looks a name up once, and refuses it if any of its addresses isn't public **or is this home's own**, as the router may answer there from inside. It learns that
address from 1.1.1.1 (`whoami.cloudflare`) every five minutes. It refuses all but GET and HEAD to plc.directory, or with `PLC_WRITES=yes` all but these and what writes one DID. With OAuth, a directory
or an AppView it has a list of requests (`-only`) and lets out no other, not after a redirect either. `check-walls` says what is on it. A stranger can name the host that it asks, and that host decides
how it answers, so what it takes has bounds:

| Of the egress proxy | At most |
|---|---|
| Addresses that are tried for one name | 4, and one of each kind if it has IPv4 and IPv6. All are looked at first, and one that is private or this home's is enough to refuse the name |
| Time for a connection: name, addresses and TLS | 10 s, and never longer than the request that wants it |
| Requests under way | 1,500 in all; 700 for each host that a rule names; 400 together for what only the rule for any host lets out. Beyond that a 503 at once, and nobody is asked |
| An answer's head | 16 KB and 200 lines |
| The kernel's buffers for a connection to a host | 128 KB each way |

**Not covered:**

- **A bug in the kernel.** The containers share it with everything on this machine, so whoever has one is out. Only a machine of its own, virtual or rented, prevents that.
- **A flood of sign-ins can keep people out who come from a new network, but only one with hundreds of addresses.** The lane where passwords are hashed has 64 places, 4 for one address. Whoever has
  signed in from their network before goes first, and addresses that keep sending wrong passwords go last. With `deploy/load-sign-ins`, whose sixteen addresses with four sign-ins at once each fill the
  lane, all 60 of people who had signed in from there before went through, in 0.4 s at most. crates/server/DESIGN.md ("The lanes") has more. Whoever is signed in notices nothing, and it is over as
  soon as the attack is.
- **Unfinished requests: it takes about 8,000 at once to shut others out**, through something that lets that many in. `deploy/load-unfinished` in the sandbox, with 40 requests from each address, all
  begun and none finished: beside 100 addresses all others got their answer, the slowest after 0.08 s, and beside 200 about a third of the others was closed out. The server ends an idle connection
  first, then one that only waits for a close, then the slowest unfinished one of the client with the most, and keeps a sixteenth free for newcomers. Through a quick tunnel 200 slow ones are enough,
  as it carries no more at once (section 7). One visitor alone can't take all room: he may have 1,000 requests and 64 MB under way on each event loop, less the
  fuller the memory for all requests is, and gets a 429 beyond that. An office or a mobile
  network behind one IPv4 address is one visitor.
- **Memory.** Added up, strangers and invited accounts together can need 4.0 to 4.4 GB, and up to 5.3 with what glibc keeps of what was freed, in a program that rustc has made (`tools/rig/rows.py`).
  That is why it has 6 GB. All of that at once hasn't been tried in the sandbox.
- **The disk watch kills the server when it is over the limit.** That is no quota: a fast writer gets some hundred MB further first. Uploads are refused when the disk has less than 10 GB to go until
  the watch would end the server (line 5c). But **`DATA_LIMIT` has no such warning:** accounts can fill it, and then the server is ended, and again at each start, until the limit is raised.
  `deploy/quick state` says how much there is, and the instance's log says it once at 80%. How fast that can go is below.
- The speed of the disk has no limit. What goes out through the tunnel has one, `UPLINK` in the settings. What the server sends to others through the egress proxy isn't counted in it.
- cloudflared runs under Landlock and Docker's usual filter, not under a list of its own.
- The server may ask the kernel with `sysinfo`, as a program from Rattle's compiler does at each start. So whoever takes over the process hears how long this machine has been up, its load, its memory
  and how many threads run on it.
- What follows a restart of the machine: nothing comes back by itself, on purpose.
- Section 7 is from Cloudflare's documentation and cloudflared's source. Lines 17b and 17c have `deploy/edge` in Cloudflare's place. It speaks with the real cloudflared by cloudflared's own code, but
  no more of Cloudflare is in it than its pages say.
- `deploy/quick` asks for the name itself, with the request that cloudflared would send, and then runs the tunnel like a named one, so that the name is known before anything is open. Cloudflare
  documents only `cloudflared tunnel --url`. If it ever refuses, `open` says so, and nothing was open.

**How large the disk has to be.** With all that its limits allow, one account takes, measured on the real store (`tools/rig/fill.py`; crates/server/DESIGN.md, "Blobs", has the whole table). Whoever
sets a new password by mail has as much again, once in an hour and once in a day, so that a thief can't keep an owner from it:

| One account | in a day | with new passwords | which stay |
|---|---|---|---|
| the most by any method, in a tree that it made for it | 1.8 GB | 3.5 GB, with ten new passwords and every other method too | 25 hours |
| preferences, if there is an AppView | 0.7 GB | twice as much | 25 hours |
| uploads of 5 MiB: 1,000, and 2,000 with a new password | 5.2 GB | 10.5 GB | until no record names them. **Never more than 2 GB in all if `DIAMONDBACK_ACCOUNT_BLOBS=2000000000` is in `SERVER_ENV`** (`deploy/quick` puts it there, for a named tunnel you have to). Then an upload gets a 400, `AccountBlobsFull` |
| records and settings, however they came: written one by one, by imports, or by an account that is turned off and on again in each hour | **never more than `DIAMONDBACK_ACCOUNT_DATA` in all**, which `deploy/` sets to a twenty-fifth of `DATA_LIMIT`: 2 GB. While an import is under way four times as much for a moment: the file, the old repository, the new one, and what is sorted for it | the same | until they are deleted |
| a repository that comes in pieces (SURFACE.md) and never comes to its end | nothing more: **the file counts in `DIAMONDBACK_ACCOUNT_DATA`**, with the records and settings, until it is imported. And the files of all accounts together leave as much of the disk free as they take | the same | six hours after its last piece, and three days at the most |

**So with N people invited and that bound for uploads: N times 7.5 GB, and 6 GB more for each of them whose import is under way.** That is 3.5 GB of what they have written in the last 25 hours, 2 GB of blobs and 2 GB of records, and it doesn't get more however long nobody looks. The 50 GB of `DATA_LIMIT` are
enough for 4 people who do their worst, three of them with an import at the same moment, and no more invite codes should be out than that, unless whoever has them is trusted. The parts of the 7.5 GB were measured apart, and nobody has run them as one. Without the bound for uploads nothing is enough. Somebody who
uses Bluesky's app all day takes 2 MB a day beside the pictures (`tools/rig/busy.py person`), so ten people who behave come to 20 GB of pictures at the most, and to 8 GB of all else in a year.

**What is passed on to other servers.** `deploy/start` and `deploy/quick open` refuse to start with `DIAMONDBACK_APPVIEW`, `DIAMONDBACK_MODERATION`, `DIAMONDBACK_REPORTS`, `DIAMONDBACK_ANY_SERVICE`,
`DIAMONDBACK_CRAWLERS` or `DIAMONDBACK_OAUTH` in `SERVER_ENV`. Without them nothing is passed on. Only `deploy/quick open --connected` (section 9) and `deploy/quick connect` (section 12) set the
AppView and the relays, and OAuth has `quick apps` (section 10): these give the egress proxy the rules that go with it. The other three have no way in at all. Three things to know about an AppView on
a public server:

- a body that is passed on may not pause for more than 10 s, so a phone that loses its signal for that long while it sends more than 64 KiB gets a 408;
- imports and preferences count in what an account may write (crates/server/DESIGN.md, "What an account writes");
- an AppView that goes wrong in 17 ways doesn't keep others from being served: `tools/net/attack/badday.py` tries that on a program.

Two walls could be harder with root. Neither is needed for the above, and neither has been tried:

    # Lets Docker pin containers to CPUs and limit their disk's speed; confine does the first itself today. After the next login or restart.
    sudo mkdir -p /etc/systemd/system/user@.service.d
    printf '[Service]\nDelegate=cpu cpuset io memory pids\n' | sudo tee /etc/systemd/system/user@.service.d/delegate.conf
    sudo systemctl daemon-reload

    # A hard limit for the data: a file system of 50 GB in a file, for the volume. It has to belong to the server's user as the machine sees it, which is 10001 in the containers.
    sudo fallocate -l 50G /srv/diamondback.img && sudo mkfs.ext4 -q /srv/diamondback.img
    sudo mkdir -p /srv/diamondback && sudo mount -o loop,nodev,nosuid,noexec /srv/diamondback.img /srv/diamondback

## 4. If somebody takes over the process

They have what the server has:

- every account's signing key, and the PLC rotation key: they can write as any account here, and move any did:plc that was made here to another server. The proxy lets out 20 writes to the directory in
  an hour, and none if they are off, but whoever has carried the key away needs no proxy;
- the session secret and the administrator's password: they can sign in as anybody here;
- all records and blobs, e-mail addresses, and password hashes (scrypt);
- your uplink and address, through the proxy: https requests to any public host, or with a list only to what is on it, but no other port, no mail, no private address.

They don't have the machine, its files, its network, other containers, or an account at Cloudflare: cloudflared's credentials are for this one tunnel and lie in a volume that the server doesn't have.
With those credentials somebody could answer for the hostname from elsewhere, until the tunnel is deleted.

What to do then: `deploy/quick end --now` or `deploy/stop --now`; copy the data's volume and the logs if they are wanted; new secrets on another build; and tell everybody who had an account. The
accounts' DIDs need the recovery key, within 72 hours after the change that has to be undone.

## 5. Running it

**Stop everything**, in about a second: the tunnel first, so nobody reaches anything any more.

    deploy/quick end       # for a quick tunnel's instance, --now as below. Data and logs stay until deploy/quick forget
    deploy/stop            # the server may finish what it is doing, 5 s at most
    deploy/stop --now      # kills all

If the machine doesn't answer any more, a quick tunnel is gone with it. A named one: delete the tunnel or its DNS entry in Cloudflare's dashboard.

**Several instances.** `deploy/quick open` refuses a NAME whose instance or volumes are still there. `NAME=diamondback-quick-two deploy/quick open` opens another one beside it, and all other scripts
need the same NAME then. The names of an instance's containers begin with its NAME **and a hyphen**: whoever writes a script of their own looks for `docker ps --filter "name=^$NAME-"`, or it stops
others too.

**Beside a quick tunnel's instance runs `deploy/guard`**, with the same NAME, from the moment when it is open. `deploy/quick` has a watcher that ends the instance when its tunnel is over, and that
watcher can be killed or hang, as every process can. The guard then ends the instance itself. It believes no "stopped" and asks Docker, tries again when `end` fails, and ends with 0 only when the
instance is over and nothing of it runs any more. Nobody starts it but you. Without it, a watcher that was killed at once leaves server, relay and egress proxy running behind a tunnel that is over:
`quick state` says `NOBODY WATCHES IT`, and `quick end` ends all by hand. An instance whose accounts others know has no guard (sections 9 and 11).

**When the machine is started anew, every quick tunnel's instance loses its name.** Nothing runs by itself afterwards, and Cloudflare forgets a quick tunnel that nobody holds: after 24 minutes it was
gone ("Unauthorized: Tunnel not found"). It may be sooner. For Cloudflare a line that is cut looks the same. `quick mend` brings back all parts but the tunnel. So:

- With the name go its accounts: a did:web for good, a did:plc until its key moves it or ends it (section 11). Data, secrets and logs stay on the disk until `quick forget`, and no other instance takes
  them over.
- **Before a restart that you plan, end an account that others know**, while the server still runs (section 9, "Turning everything off"). Afterwards nobody can.
- What has to outlive a restart needs a named tunnel. `deploy/start --public` brings it back by hand; that way after a real restart hasn't been tried.

**If the machine gets into trouble, the server closes**, whoever caused it: an instance whose tunnel has had no connection for ten minutes stops everything. The sandbox's limits hold the server back
from the machine, and not the machine from the server. So run whatever may never end under `tools/limited`.

### An update of a quick tunnel's instance

Another build's server under the same name, with the same data. Tunnel, name, secrets, accounts and settings stay, and so do the relay and cloudflared with its door, which are those of the build that
has opened it: a change in those needs a new instance. In the new build's checkout, with the new build in `NEW` and the older one in `OLD` (the folders that were `DIAMONDBACK_STATE`; the instance is a
folder in `OLD`):

    deploy/check-upgrade OLD NEW                              # about ten minutes, on loopback: whether the new program takes over the old one's data
    deploy/check-back --from OLD_CHECKOUT OLD                 # with DIAMONDBACK_STATE=NEW: whether `back --keep` could be used afterwards
    DIAMONDBACK_STATE=OLD deploy/quick update NEW --expect SHA256_THAT_RUNS SHA256_THAT_COMES          # --despite LINES as with open
    DIAMONDBACK_STATE=OLD deploy/quick state

From then on every command for this instance runs in the newer checkout, with `DIAMONDBACK_STATE=OLD` as before. Both checkouts and both builds' folders have to stay as they are while it runs: the
newer checkout's watcher goes on after the update, in the place of the one that `open` had started.

- *What it wants before it touches anything:* the whole list has passed on the new build, and that has no stand-ins and nothing that isn't committed; `check-upgrade` has passed for these two builds;
  all images are there; the server runs; and the disk has room for a copy of the data. **It builds nothing:** what comes is the image that was checked. With `--expect` it also compares the programs
  themselves with the two hashes that it was told. They are in `NEW/upgrade-from-TAG`.
- *How to make rustc's program again and compare it* (half a minute, no Docker). The first half of a tag is the commit, and the image's label has the program's sha256. Another home folder or another
  rustc may give other bytes, and that alone says nothing against an image:

      docker image inspect -f '{{index .Config.Labels "program"}}' diamondback.invalid/diamondback-server:TAG
      git clone . FOLDER/tree && git -C FOLDER/tree checkout COMMIT
      FOLDER/tree/deploy/program FOLDER/rig SHA256      # "that is the same program", or status 1

- *Which settings the server gets.* A server that is told a setting that it doesn't know ends at once. So `start`, `update` and `back` ask the program in the image first, while nobody waits yet. The
  server that comes with an update has to know all of them. An older one, in `back` or in `TAG=... deploy/start`, goes without what it doesn't know if that is a number and the newer server knows it,
  and that is said. Anything else is refused before anything is touched. A server that comes back by itself, after an update that failed, is told exactly what it was told before. The relay and the
  door stay, so the server gets at most as many connections as fit below theirs.
- *What happens:* cloudflared gets no new connections to the server any more, and what is under way may end. The old server gets a SIGTERM and has to say that it ended in order. Its data are copied.
  The new server starts on them, and the egress proxy is exchanged if it is another program. It has a minute to answer, and has to have all accounts as they were, and all its walls. Only then the
  visitors come in.
- *What visitors see:* a request that takes longer, 3 to 12 s with 200 MB of data on a busy machine, and now and then a 502 (the next point). The time for the copy grows with the data. Whoever has
  waited for 100 s gets an error page of Cloudflare's. An upload that is under way has 5 s to end. Readers of the firehose are cut with code 1001 and come back with their cursor.
- **Known: a request can get a 502 in the moment when the old server ends.** cloudflared keeps connections to the server for the next requests, and a server that ends closes those that nobody uses. If
  cloudflared sends a request on one of them within the few milliseconds until it hears of that, the server never sees it, and the visitor gets a 502. Each visitor can lose the one request that he has
  under way: 3 of about 8,700 requests in 37 updates. **A write that gets this 502 was not done**, so it can be sent again. The server could make it rarer: after a SIGTERM leave the unused connections
  open for a moment, and answer what still comes on them with `Connection: close`. That isn't built.
- *If something goes wrong* the old one comes back by itself, on the copy, that is with all that anybody was ever told. The command then ends with 1, and the instance's log has a line `back to TAG:
  WHY`. If the update itself is killed, the watcher finishes it within some seconds: back if the new one wasn't healthy yet, and forward if it was. If the watcher was killed too, `deploy/quick settle`
  does it by hand. A step that hangs is killed, and the whole update after five minutes.
- *An update that fails takes one thing away:* the way back over the update *before* it, with the copy of the data from then.
- *If nobody gets in after one:* cloudflared's door is shut while the server is away, and Docker can refuse to shut or to open it. Then the command says so and ends with an error, and the watcher goes
  on until it's open. `quick state` says `IS SHUT` if it is without an update, and `quick mend` opens it.
- *If the egress proxy of the old one doesn't start on the way back*, the server goes on without it. The log says `THE EGRESS PROXY OF TAG DOESN'T START` and why. `deploy/quick mend` tries again. If
  people may sign in by OAuth and the older proxy doesn't know what that needs, `deploy/quick apps --stop all` is what helps.
- *Codes and app passwords.* A code that the server mailed before an update may not be good after it, and whoever still has one has to ask for another. crates/server/DESIGN.md ("An older program")
  says what a newer program writes in another way, app passwords among it.
- *Files of records in spaces.* A program from before there were spaces doesn't know them. It leaves their rows, but if somebody there deletes a public post with a picture that a record in a space names too, the picture's file goes. The newer
  program then says once a day in its log that a record in a space names a file that isn't here, and for which account. Whoever has the picture can upload it once more. crates/server/DESIGN.md ("Spaces", "Rows") has the rest.

**Later nothing goes back by itself, and there are two ways by hand.** The copy from before the update is there until the next update, or `forget`. `deploy/quick back` first says since when, and which
accounts have written since then. Then:

- **`deploy/quick back --keep` runs the older build on the data as they are, losing nothing**, for a new build that turned out faulty but has written data that must be kept. It takes the same course
  as an update, with a copy first.
  - **By itself it comes back to the newer one only if the older one doesn't start, or isn't well by the health check.** That reads no account's rows. A row that the older program can't read shows
    later, as a 500 for the account concerned, while all others are served.
  - So it goes only between two programs for which `deploy/check-back` has passed. That gives an account each kind of row in that table, goes back, and asks the older program for what the table says.
    Then it writes a line with the sha256 of both programs into the older build's folder, and `back --keep` looks for that line. `--keep --untested` goes without it, and says what may break.
  - `check-back` doesn't go forward again. After a way back, look at crates/server/DESIGN.md before you go forward.
- **`deploy/quick back --lose-it` goes back to the copy from the update, and all that was written since then is lost:** records, uploads, passwords, invite codes. What somebody has ended since then is good again, such as a session or an app password. What began since then is over for good. It is for when the data themselves
  are damaged. Once a relay knows this server, a faulty version is best mended by another update, and not by this ("Older data", below).
- While people may sign in by OAuth, get a DID in the directory, or use an AppView, neither goes to a build that wasn't tried with that (lines 17e, 17g, 17h): both refuse before anything is touched,
  and say what to stop first.

### An update with a named tunnel

    deploy/build && deploy/check-all && deploy/update

It is away for some seconds, and **there is no copy**. If the new build doesn't start, `update` goes back to the one before. That doesn't undo what a new version has changed in the data. So stop and
copy the volume first, and have `deploy/check-upgrade` say whether the new program takes over what the old one has left, and whether you could go back (tools/rig/README.md). cloudflared has a fixed
version and digest in `deploy/Dockerfile` and doesn't update itself; look for a new one about once a month.

### If the clock was wrong

See to it that something keeps the machine's clock right (`timedatectl` says "System clock synchronized: yes"). The server's log says when somebody has set it: "the clock was set back by 3600 s".

**If the clock was behind**, set it. Nothing is lost by that.

**If it was ahead by more than 5 minutes, whoever wrote then isn't heard until the clock comes there.** Each commit has a time, its `rev`, and that has to be later than the one before. So such an account goes on from the time that was wrong. A relay refuses a commit whose time is more than 5 minutes ahead,
and doesn't remember it (indigo's relay, `cmd/relay/relay/verify.go`; other relays may do something else). Here the posts are all there, and elsewhere nobody sees them. Accounts that wrote nothing meanwhile notice nothing.

- **Set the clock as soon as you see it.** Each write until then may add an account. A restart isn't needed: from then on all others get right times again.
- **Which accounts are concerned** `com.atproto.sync.listRepos` says. It has each account's `rev`, and these sort as their times do: let somebody write whose `rev` is right. Those that sort far after that one are from the future.
- **For minutes or hours, wait.** Once the clock is there, the next commit of the account is heard, and whoever follows it sees that some are missing and gets the repository.
- **For longer the account can move** to a server whose clock is right. An import there makes a new commit with a time of today, and relays take that, as they never took the ones from the future. That goes by the reference's code and by ours, and wasn't tried with a relay. It can come back here once it was deleted here.
- Nothing here can set an account's `rev` back. A copy of the data from before that moment does it for all, and has its own price: the next section.

### Older data under the same name: don't put them back without reading this

**This is about copies that you have made by hand.** `diamondback restore` makes a data folder from a backup ([BACKUPS.md](BACKUPS.md)), and with that none of the below happens.

Every event of the firehose has a number, and a relay remembers the last one that it had. A copy goes on with the numbers from where it was made, and those have been given before. A relay that is
further on is refused ("Cursor in the future."), and may stay away until somebody requests a crawl of this host. If that is once the server has passed the relay's number, it goes on from there, and
has none of what came before: posts, deletions and new accounts are missing elsewhere, and nobody is told. If there is no other way than to go back:

- Say it to whoever runs the relays that follow this server, and ask them to begin anew with it, without a cursor. Nobody can do that from here.
- What was written since the copy is lost here, and is still there elsewhere. A repository's next commit here then doesn't fit on what others have of it. What they make of that hasn't been tried.
- With no data at all it is simpler. A server that starts anew under its old name begins with numbers behind those of before. A relay that comes back with its old number isn't refused, hears that it
  may have missed something, and gets all that is new. Nobody tells it that the accounts of before are gone. This needs a clock that is right, and a first life that wrote less than 4 MB a second on
  average. If the clock can't be right the server says so at that first start: stop it, set the clock, remove the new data and start once more, before anybody writes. (crates/store/DESIGN.md,
  "Positions".) It is the same for a name that another PDS had before, if that counted from 1, as the reference does.

### Secrets

They are made on the first start: 32 random bytes each for the rotation key, the session secret and the administrator's password. They are in the volume `NAME-secrets`, readable by the server's user
only. The server gets their file names and not their values, so neither `docker inspect` nor `/proc` shows them. If the data is there and a secret isn't, `start` refuses.

- **If the rotation key is lost, the did:plc accounts made here can never be changed again**, but by a recovery key that somebody gave at the sign-up. `deploy/backup-secrets FILE` makes a copy, as
  secret as the accounts, for another disk. `--compare FILE` says whether it is still that of what the server has, and `--restore FILE` puts it into an instance that has never been started.
- **A new or lost session secret ends all sessions, all codes in mails that are on their way, and all app passwords**, which people then have to make anew.

### Logs

`docker logs NAME-server` (or `-relay`, `-egress`, `-cloudflared`). At most 40 MB for each, the oldest go first, and all of a container's go with it, which every start and update does. Nothing is sent
anywhere.

- The server logs its start and its own failures, not requests. A line can have a DID, or part of what the PLC directory said. No visitor's address. If Docker doesn't take a line, the server loses it
  and goes on.
- The egress proxy logs requests that failed, with the URL up to the `?`: so handles and hosts that somebody asked for, and where such a host leads on to. What follows after the URL can have words of
  that host's. So only a line that begins with a host, and not with `GET`, is the proxy's own word about how often that host was asked. With an AppView it logs, each five minutes, how often that and
  the relay were asked. An account's DID is in that line only if it has had half of its share or more.
- cloudflared logs warnings and errors, and line 17b looks that no address or query of a visitor is among them. That was tried with HTTP/2, so `tunnel.yml` has to stay with it. Its level "debug" would
  write whole headers with tokens, so it must never be set here.
- Cloudflare itself sees every request in the clear, passwords included, and has its own statistics of visitors.

## 6. What can't be undone

- **PLC entries.** An account with a did:plc is an entry in a public log that nobody can remove, not by deleting the account either: the handle, the hostname and the public keys stay in it forever
  ([spec](https://web.plc.directory/spec/v0.1/did-plc)). So hostname, rotation key and a recovery key that isn't on this machine (`DIAMONDBACK_RECOVERY_KEY`) should be final before the first one,
  which a quick tunnel's never is. The server writes one entry per new account, and another that ends it if the account then can't be made. If it is killed in between, the next start only names the
  DID in the log, and ends it when it is started once with `DIAMONDBACK_END_DIDS`.
- **A did:web account instead**, as `deploy/first-account` makes it, is a file at `https://NAME/.well-known/did.json`, and the directory never hears of it. NAME is a second quick tunnel's, and the
  handle too. When one of the two tunnels ends, the DID leads nowhere, for good.
- **Relays.** The server asks none unless it is told to. Otherwise a relay hears of it only if somebody else asks it to crawl, which anybody can do for any hostname. From then on it keeps what it has
  seen: accounts, records, their order. A server that later starts afresh under the same name has other accounts there, and one that goes back to older data gives numbers a second time (section 5,
  "Older data"). So use another hostname for tests that will be wiped.
  - With relays in the settings each one gets a `requestCrawl` with our hostname after the first event, and after that at most once in 20 minutes, when there is an event. After each start, and
    when somebody leaves who had the firehose open for 20 minutes, all are asked about 1, 5, 10, 20 and 40 minutes later too, without an event. A failure is a line in the log. If the log says nothing within a minute after such an event, they took it.
  - A relay that doesn't know the host yet connects without a cursor, so it never gets the event that had it asked, nor any from before. So first have the tunnel up, write once, wait until the relay
    is connected, and only then write what is to be seen elsewhere.
  - Don't ask often. Whoever runs a relay can block an address, and then everybody behind it is without that network.
  - A DID in the directory brings no relay by itself, but it names the server's address to everybody who follows the directory's log.
- **The hostname itself.** With a domain of your own the certificate is in public logs from the first minute, and scanners read those: strangers come within minutes. A quick tunnel's name is below
  Cloudflare's own certificate for `*.trycloudflare.com` and in no such log, so it takes longer until strangers find it. That is no protection: the first account's DID document names it to everybody.
  Whether Cloudflare gives an old name to somebody else later, its pages don't say.
- **The program's name**: `/xrpc/_health` says `diamondback` and its version to everybody, and `/` says what it is.
- **What strangers write.** With invite codes required (the default, and `tunnel-up` insists on it), only whom you give a code can have an account.

## 7. What the tunnel changes

From Cloudflare's documentation and cloudflared's source.

**A quick tunnel** ([its page](https://developers.cloudflare.com/tunnel/get-started/quick-tunnels/)) is meant "for testing and development only":

| What it says | For this server |
|---|---|
| "Each Quick Tunnel supports up to 200 in-flight requests. Additional requests return a 429 response." | Everybody who reads the firehose is one of the 200, for as long as he reads, and so is everybody whose request takes long. `deploy/quick` sets `DIAMONDBACK_CLIENT_CONNECTIONS=40`: at most 80 on both loops for one visitor, and 16 for the firehose, so it takes three visitors to keep the others out (line 17b). Fewer would hurt people: a page with many pictures asks for dozens at once. Good enough for a trial, but not for many readers |
| "Quick Tunnels have no uptime guarantee." | The instance can be over at any moment, with its accounts. Nothing that matters may be on it |
| "The hostname changes each time you create a Quick Tunnel." | An instance per name. Handles below it end with it. The DIDs in a directory can follow the instance to its next name (`deploy/quick again`, section 11) |
| "Quick Tunnels do not support Server-Sent Events (SSE)." | There are none. WebSockets work |
| No zone, so no settings | You can't switch anything off. `Cache-Control: no-transform` keeps blobs and CARs as they are |
| The certificate is for `*.trycloudflare.com` | No handles below the name, so `HANDLES` is empty, and an account needs a name of its own as its handle |
| One connection, where a named tunnel has four | When Cloudflare restarts the server that it leads to, everything breaks off for some seconds. cloudflared connects again by itself, with the same name |
| cloudflared's own notice: "Cloudflare reserves the right to investigate your use of Tunnels for violations", under its [terms](https://www.cloudflare.com/website-terms/) | Whoever starts it accepts these terms |

**Slow readers, in both kinds.** Cloudflare passes an answer on as it comes, and doesn't keep a whole one to protect the server ([Response
Buffering](https://developers.cloudflare.com/rules/page-rules/reference/settings/) is a setting for Enterprise). No page says what happens when the visitor reads slowly, so the server has to bear it
by itself: line 8 tests that, and line 27 shows how it is with the real tunnel.

What takes long there isn't the slow readers. Cloudflare takes their answers off the server at once, 40 MB for eight of them, and all of it goes over one connection and your uplink. What cloudflared
has written to that connection waits in order, up to 4 MB in the host's socket alone, and at 4 MB a second a small answer behind it waits for a second and more. So the door sends no faster than
`UPLINK`: then those buffers stay empty, what waits, waits in the door, and there a small answer comes before all downloads, and the downloads share the rest evenly (`deploy/relay/share.go`). Measured
with an uplink of 3.1 MB a second and eight such readers: 3.87 s at most for small answers without it, and 0.07 s with 2.5 MB a second. **`UPLINK` has to be less than the uplink really takes**, or it
does nothing; and it is what all visitors together get.

| | With the tunnel | For this server |
|---|---|---|
| Client address | All connections come from the relay, so from 127.0.0.1. `CF-Connecting-IP` has one address, the visitor's. To `X-Forwarded-For` Cloudflare appends it, and what stands before is the visitor's own invention ([headers](https://developers.cloudflare.com/fundamentals/reference/http-headers/)) | The server takes `CF-Connecting-IP` (`DIAMONDBACK_CLIENT_HEADER`, which `deploy/` always sets) and no other. It has to be there exactly once, with one address, or the answer is a 400, but for `/xrpc/_health`. Cloudflare refuses who sends that header himself ([error 1000](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/cloudflare-1xxx-errors/error-1000/)) |
| WebSockets | On every plan, if the zone's setting is on (a named tunnel's). Idle ones are closed after a time that isn't published, and all when Cloudflare updates its servers ([WebSockets](https://developers.cloudflare.com/network/websockets/)) | It pings after 36 to 45 s of silence. Consumers have to come back with a cursor |
| Upload size | 100 MB on Free and Pro, then a 413 of Cloudflare's ([limits](https://developers.cloudflare.com/cache/concepts/default-cache-behavior/)) | Blobs: 5 MB, or what `DIAMONDBACK_BLOB_LIMIT` says, but a video of more than 100 MB comes through no tunnel. Only the server itself can fetch one, when an account moves here. importRepo takes a file as long as an account may be large (`DIAMONDBACK_ACCOUNT_DATA`, 2 GB with `deploy/`), but through the tunnel only what Cloudflare lets through: a repository of some 300,000 records (98 MB with those of a usual account) can move here as one file. **A larger one comes in pieces** of up to 90 MB, for which plain HTTP is enough (docs/SURFACE.md, "A repository that comes in pieces"). Or the server fetches it, with `DIAMONDBACK_PULL`. `deploy/` has no setting for that yet: the egress proxy has to let requests to any PDS out |
| Time | 125 s without a byte from the server: 524. 30 s in which it doesn't read an upload: 524 ([limits](https://developers.cloudflare.com/fundamentals/reference/connection-limits/)) | The slowest answer is createAccount, 55 s at worst. An importRepo of 98 MB takes some seconds once it is here, and longer if others import too. If Cloudflare gives up first, the import goes on, and checkAccountStatus has the new repository when it is through. With a file in pieces an empty last piece asks for the answer |
| Certificates (a named tunnel's) | The free one is for the domain and one level below it ([limits](https://developers.cloudflare.com/ssl/edge-certificates/universal-ssl/limitations/)). More needs Advanced Certificate Manager; Total TLS isn't for tunnels ([Total TLS](https://developers.cloudflare.com/ssl/edge-certificates/additional-options/total-tls/)) | The hostname, section 2 |
| HTML | E-mail addresses in `text/html` are rewritten by default ([obfuscation](https://developers.cloudflare.com/waf/tools/scrape-shield/email-address-obfuscation/)), so a blob of HTML would no longer match its CID | `no-transform`, and the setting |

**The zone's settings**, for a named tunnel. WebSockets on. Off: Browser Integrity Check, Bot Fight Mode, Email Obfuscation, Automatic HTTPS Rewrites, Rocket Loader, Pseudo IPv4, "Remove visitor IP
headers", Under Attack mode. All of them answer, change or refuse requests that relays, apps and scripts send. A WAF rule that skips `/xrpc/`, and with OAuth `/oauth/`, `/account` and `/.well-known/`
too.

## 8. The server's program: with a proof, or by rustc

`deploy/build` alone has rustc compile the crates (`nightly-2026-08-15`; `RATTLE_ENV` can name a file that puts it on the PATH). **No proof speaks of that program**: it checks bounds and overflow at
run time, and a mistake there ends it.

The other one is the program with a verdict, that is with a theorem about its very bytes (docs/MEMORY-SAFETY.md):

    tools/rattle/build-proved COMMIT FOLDER
    PROVED=FOLDER deploy/build

`deploy/build` takes it only if `FOLDER/diamondback.made-from` names its hash, a verdict `proved` without axioms, and a commit whose `crates/` are those of this checkout, and if the filter of this
checkout lets it make all the calls that it can (`tools/rattle/check-calls.py`). It isn't changed by a byte, so it still names our source files and has symbols. The image is given to nobody, and only
a panic's text in the log shows such a name. Everything else that `check-binaries` looks for is looked for in it too. `check-walls` compares the hash of the program that runs with the one that the
build had.

What `compile.py` makes is for trying the sources quickly, and `deploy/quick open`, `quick update` and `tunnel-up` refuse it:

    tools/rattle/compile.py COMPILER --checked --optimize 3 --link --out FOLDER diamondback
    BINARY=FOLDER/checked/diamondback.link deploy/build

`BINARY=` takes any program that is static. `without-places` writes `place-001....` over the names of our files in it, which its panics would tell, and keeps the table in `$DIAMONDBACK_STATE/places`.

**The filter and the theorem.** The theorem that the program touches no memory but its own holds only for a process in which no filter refuses a call. So the filter refuses none that such a program
can reach, also those that it would do without (`dup2`, `getcwd`, `readlink`, `sysinfo`), and `confine` has the program ignore `SIGXFSZ`: the limit for one file then makes the write fail and doesn't
end the server. Rattle's machine code has a number before each `syscall`, so all the calls that it can make can be read out of the program: `deploy/measure --code FILE`, and with their arguments
`tools/rattle/check-calls.py PROGRAM`. `tools/rattle/try-calls.c` makes each call in the server's place, behind Docker's own filter too. Run both after a new Docker or another compiler.

**How such a server ends without a word.** If it gets no memory from the system, or runs out of stack, it ends with signal 5 (exit status 133) and its log just stops. Only the kernel's log says so:
`journalctl -k | grep traps:`. A panic leaves its text in the server's log and ends it with signal 4 (132). The limit of the container's memory is a third thing: signal 9, 137, and a line `Memory
cgroup out of memory` in the kernel's log.

## 9. A trial with one account on the real network

This is for an instance of its own, with **one account that you make for it and end again**, to see whether the network takes your server: whether somebody whose account is there can write a post that
shows in Bluesky's app. Nobody else can have an account on it. For an instance with people on it there is section 12.

Three servers of others get to know of it, besides Cloudflare:

| Who | What it is | What it gets from the server | What it keeps |
|---|---|---|---|
| Relay, such as `bsky.network` | reads all accounts' servers and hands on what happens there. Anybody can listen to it, and many do | the server's name, once, as a request to come and read. After that it reads the posts by itself | the name, the account's DID, and the posts for some days |
| AppView, such as `api.bsky.app` | makes profiles, timelines and threads of that. Bluesky's app shows what it says | what the relay hands on, and each request of whoever uses the app with that account | profile, posts and likes, until it hears that they are deleted |
| Directory, `plc.directory` | a public log of accounts: which server has whom, by which keys | nothing for a did:web. For a did:plc two entries, and one more for the end | **everything, for ever** |

Take a **did:web** first. That is a file at an address of the account's own: when the address is gone so is the account, and no log knows of it. It shows already whether posts come through. A
**did:plc** is an entry in the directory, as nearly everybody has one, and its three entries stay for ever.

- **Those who run these servers see your address on the internet** with each request. Visitors don't.
- **Whoever looks at the server's name sees which program runs there**, and after step 3 the name is in the relay's public list of servers, so people and crawlers will look.
- **What the account posts is public.** Others who listen to the relay may keep it for as long as they like, also if you delete it.
- Keep it short, and stay with it: minutes or hours, and not days. Nothing turns it off but the last steps.

### Before the first step

1. A build that has passed `deploy/check-all` and `deploy/check-connected`. `quick open --connected` refuses one that hasn't. The second goes through all of this section against stand-ins.
2. A file with three lines, for which no script has a default. For a did:web the directory is one that doesn't exist, as nothing there needs it:

       PLC_URL=https://plc.invalid             # or https://plc.directory, for a did:plc
       APPVIEW=did:web:api.bsky.app
       CRAWLERS=https://bsky.network

   The egress proxy then lets out these requests and no other: the AppView's methods, the relay's one method for asking it to come, the two files with the account's own name, and reading the
   directory. **The server itself never writes to the directory on such an instance.** For a did:plc `first-account` does, from this machine.

### The steps

A relay that hears of a server for the first time gets only what happens from then on: not the event that had it asked, and nothing from before. And it is asked at the server's first
event, and again some minutes later. So the tunnel is up first, the account's own beginning is the event that has the relay asked, and **profile and post come only once the
relay reads**.

    export NAME=diamondback-quick-trial DIAMONDBACK_STATE=THE_BUILD
    deploy/quick open --connected ~/SOMEWHERE/network                          # 1

    # From here on others hear of it
    deploy/first-account                                                       # 2 and 3, for a did:web
    docker logs $NAME-server 2>&1 | grep 'to crawl'; deploy/quick state        # 4: does the relay read? See below
    deploy/first-account --ask POST /xrpc/com.atproto.repo.putRecord "$PROFILE"       # 5
    deploy/first-account --ask POST /xrpc/com.atproto.repo.createRecord "$POST"
    deploy/first-account --ask GET '/xrpc/app.bsky.actor.getProfile?actor=DID'        # what the AppView says, asked through the server
    deploy/first-account --gone                                                # 6
    deploy/quick end && deploy/quick forget                                    # 7

    # For a did:plc, in the place of 2 and 3, and of 6. KEYS is a folder that isn't there yet, in no checkout and no build
    deploy/first-account --plc $KEYS                                           # prints the two entries, and sends nothing
    node deploy/world/network.mjs $REFERENCE --check $KEYS                     # the directory's own library checks them. Then copy $KEYS to another machine
    deploy/first-account --plc $KEYS --send-for-good https://plc.directory     # THIS STAYS FOR EVER
    deploy/first-account --gone --plc $KEYS --send-for-good https://plc.directory

What the account says goes into two lines before that. The scripts put the account's own DID in the place of `DID`, and the time in that of `NOW`:

    PROFILE='{"repo":"DID","collection":"app.bsky.actor.profile","rkey":"self","record":{"$type":"app.bsky.actor.profile","displayName":"...","createdAt":"NOW"}}'
    POST='{"repo":"DID","collection":"app.bsky.feed.post","record":{"$type":"app.bsky.feed.post","text":"...","createdAt":"NOW"}}'

| | What is done | What others can see then | What can't be undone |
|---|---|---|---|
| 1 | The server starts, under a new name from Cloudflare, with the tunnel | Only who guesses the name. Nobody is told of it, and there is no account | Nothing |
| 2 | `first-account` gets a second name from Cloudflare. It becomes the account's handle, and two small files there say that the account is yours. Then the server makes the account | The two files, for who guesses that name. With a did:plc everybody sees the DID, the handle, the server's name, the public keys and the time of both entries, in a log that is copied all over the world | With a did:plc **both entries, by nobody** |
| 3 | **In the same command, a moment later:** the account becomes active, and with that the server asks the relay to come (`requestCrawl`) | The relay has the server's name in its public list, and comes back to it by itself from now on | The relay knows the server's name from now on, and so does whoever looks at that list |
| 4 | Look whether the relay reads (below). Nothing is written or sent, unless it refused | Nothing new | Nothing |
| 5 | The profile, and one post. That is the first that the relay hears of the account | Account and post, as anybody's in Bluesky: profile, search, other apps | The DID and the handle are known from now on |
| 6 | The server deletes the account and says so to the relay, which tells the rest. A minute later the two files go. With a did:plc the third entry goes to the directory: this DID has ended | The profile is gone from the app. Who asks the relay for the account hears `deleted`, and the directory says that the DID isn't available any more | The account can't come back. The end of a did:plc is for good, as the first of its keys has signed it, and the three entries stay |
| 7 | The server, its data and both names go | Nothing answers at either name | The data. The relay keeps the server's name in its list |

**Step 4: whether the relay reads.** Three places say so, and none needs an account:

- *The server's log.* `relays are asked to crawl NAME: https://...` is from its start, and says only what is set. After the first event, up to 30 s later, a line `... didn't take our request to crawl
  us: WHY` says that it failed. No such line half a minute after step 3, or after a write that changed something: they took it.
- *`deploy/quick state`* says how many requests are under way in the tunnel, by cloudflared's own count. Whoever reads the firehose is one for as long as they read. Before the account is there it is
  0, and with the relay 1.
- *From outside*, the relay itself: `curl "https://bsky.network/xrpc/com.atproto.sync.getHostStatus?hostname=THE_SERVERS_NAME"` says `active` once it has taken the request. After step 5 `curl
  "https://bsky.network/xrpc/com.atproto.sync.getRepoStatus?did=THE_DID"` says whether it has the account, and `https://bsky.app/profile/THE_HANDLE`, in a browser where nobody is signed in, whether
  the AppView has it. Once is enough for each.

**If the log says that it wasn't taken** because of something here (the egress proxy, no answer), wait: the server asks again by itself, about 1, 5, 10, 20 and 40 minutes after the
first time. After that it takes an event, such as a profile without a word, which step 5 replaces:

    deploy/first-account --ask POST /xrpc/com.atproto.repo.putRecord '{"repo":"DID","collection":"app.bsky.actor.profile","rkey":"self","record":{"$type":"app.bsky.actor.profile","createdAt":"NOW"}}'

`createdAt` has to be in it: the same profile once more changes nothing, so there is no event, and nobody is asked. An answer with a `commit` in it is one that changed something.

**If the relay itself said no**, stop: `deploy/first-account --gone --unheard`, as nobody knows of the account, then `deploy/quick end` and `deploy/quick forget`. It can refuse all names below a
domain, and more new servers on a day than it wants. The server would ask again, five times within the hour or so, and then with an event each 20 minutes.

**If the relay has read and has gone away**, `state` says `0 requests under way`, and it doesn't come back by itself after more than some three minutes. If it had
read for 20 minutes, the server asks it about 1, 5, 10, 20 and 40 minutes after it has left. If you don't want to wait for that, ask it yourself, once, and look again a minute later:

    curl -X POST -H 'Content-Type: application/json' -d "{\"hostname\":\"$(cat $DIAMONDBACK_STATE/$NAME/name)\"}" https://bsky.network/xrpc/com.atproto.sync.requestCrawl

### Whom the server asks, and who can make it

| Asked | By whoever has no account here | By the one account, so whoever has its password |
|---|---|---|
| AppView | **nothing.** What isn't here is looked up for nobody who isn't signed in (`DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY`, which `--connected` insists on) | everything that Bluesky's app shows: one question for most requests, and up to six for some while a new post is on its way |
| Directory | for a did:web nothing. For a did:plc the account's own entry, and no other: once an hour if they ask who has the account, and up to 10 times a minute if they send uploads in the account's name with a wrong signature. If the directory doesn't answer, once a minute | the same |
| Relay | whoever reads the firehose for 20 minutes and leaves has it asked to come, 6 times in an hour at most | the request to come, after an event, once in 20 minutes at most, and some more after a start or when somebody has left who read the firehose for long. Never more than 8 in an hour |
| The account's own two files, through Cloudflare | for a did:web, once an hour if they ask who has the account. If the file can't be had, once a minute | the same |
| Anybody else | **nothing**, whatever they send. With OAuth on that isn't so: section 10 | nothing |

### Turning everything off, so that nothing stays alive elsewhere

Only this server, under this name, can tell the relay that an account is over, and the relay tells the AppView. So the account goes first, while the relay still reads, then its DID, and the server
last.

| | Do | It is done when |
|---|---|---|
| 1 | Sign out in Bluesky's app, if somebody signed in there with this account | |
| 2 | `deploy/quick state` | it says `1 requests under way`: the relay reads. If it says 0, nobody would hear of the end, and `--gone` refuses: step 4 has what to do. If something `HAS ENDED`, `ISN'T THERE` or `HASN'T BEGUN`: `deploy/quick mend`. The account's own name isn't needed for this, only the server's |
| 3 | `deploy/first-account --gone`, and with a did:plc `deploy/first-account --gone --plc $KEYS --send-for-good https://plc.directory` | `curl "https://bsky.network/xrpc/com.atproto.sync.getRepoStatus?did=THE_DID"` says `"status":"deleted"`, and the account's page at `https://bsky.app/profile/THE_DID` shows nobody |
| 4 | Only with a did:plc: look at the directory | `curl https://plc.directory/THE_DID` says that the DID isn't available |
| 5 | `deploy/quick end`. It refuses as long as the account is there. **It doesn't know whether the relay has heard of the end**, so row 3 has to be true first | |
| 6 | `deploy/quick forget` | `docker ps -a` and `docker volume ls` show nothing with this NAME |

**If the relay doesn't say `deleted` after some minutes, leave the server on.** The server keeps the account's end among its events for a day, but after `quick end` nobody can say it any more. Ask the
relay to come, as above. It goes on where it stopped, so it gets the end, and hands it on.

### If something breaks in between

From the moment that there is an account, and also after it is deleted, nothing here ends by itself because a part of it has. What is left stays on until `deploy/quick end`, and somebody has to look.
`deploy/quick state` says what is missing.

- **The tunnel is away for a while**: `state` says `0 connections with Cloudflare`. Wait, but not for long, as Cloudflare forgets a quick tunnel (section 5). cloudflared goes on trying, at longer and
  longer distances, and comes back with the same names. After more than some three minutes the relay has given the server up, and has to be asked. A connected instance waits for six hours, and only
  then ends itself.
- **`state` says that something `HAS ENDED`, `ISN'T THERE` or `HASN'T BEGUN`, or `NOBODY WATCHES IT`**: `deploy/quick mend`. It starts what is missing, with the same data and names, and ends with what
  `state` says. If it is cut off, the same command again goes on from there.
- **The account's own name doesn't come back**, but the server's does: end the account now, as in step 6. That needs the server and its name alone.
- **It has to be off at once**: `deploy/quick end --now`. Then nobody outside hears of the account's end, and the next two points hold.
- **The server's name is gone for good while the did:web's account is active.** Then profile and post stay in Bluesky's app as they were, with a handle that is shown as invalid, and nobody can remove
  them any more. So the time between steps 5 and 6 should be short, and there should be nothing in the post that may not stay.
- **The same with a did:plc's account.** Here the key in `$KEYS` is enough to end the DID, without server, build or data:

      curl -H 'Content-Type: application/json' -d @$KEYS/3-end.json https://plc.directory/$(jq -r .DID $KEYS/did)

  The file is signed since the entries were printed. If somebody changes the DID with the server's key, this file ends it all the same within 72 hours after that. Whether the AppView hides the posts
  of a DID that has ended without its server's word hasn't been tried.
- **`$KEYS` is lost.** Then the account can be deleted as long as the server runs, but nobody can end the DID any more. It stays in the log, active, and leads to a server that isn't there. That is why
  there is a copy.
- **A command is cut off.** The same command again goes on from there. It asks the directory first what it has, and sends nothing twice.

**What has been tried.** `deploy/check-connected` goes through both kinds of account, each with a new server, by the commands above, against stand-ins that nobody outside can reach: the directory is
the reference's own server, the relay is indigo's, cloudflared is the real one, and the AppView is a small one with the reference's code for signatures and commits. Each part of the tunnel, the relay
and the egress proxy is killed, and `mend` brings them back. On the real network the relay took a name of `trycloudflare.com`, and the AppView had a post within a second. "Turning everything off" was
only tried against the stand-ins.

## 10. Apps that people sign in to by OAuth

It is off until you switch it on, on an instance that is open:

    deploy/quick apps --let any                                          # people may sign in to whichever app they like, as with the reference
    deploy/quick apps                                                    # what it is now
    deploy/quick apps --stop https://HOST/PATH                           # this app is out, for everybody
    deploy/quick apps --stop http://localhost                            # and all programs on somebody's own computer
    deploy/quick apps --let https://HOST/PATH                            # takes that back
    deploy/quick apps --stop all                                         # there is no OAuth any more

It takes a build that has passed `deploy/check-connected --only apps` (line 17e). The settings behind it are `OAUTH_APPS` and `OAUTH_REFUSED`. An update takes them along, and refuses a build that
wasn't tried with an app.

**What it opens.** With OAuth an app sends somebody to a page of this server, where they sign in, and gets tokens in place of a password. An app is known by its `client_id`, which as a rule is the
address of its own document, and the server fetches that. Anybody may name one, without an account. So:

| Asked | By whom | How often |
|---|---|---|
| **Any public host, for an app's document or its keys**: `GET` with https at port 443, at most 64 KB and 5 seconds. It sees your address | anybody who finds the server, by naming an app | 20 in five minutes for one address, 100 for one host, and 600 for all strangers together. An app that somebody here uses has 20 and 30 permission sets of its own first, and then goes on with what all share |
| The DNS below `_lexicon.`, for a permission set that an app names, then the directory or a file at a host, and a server of the set's owner | the same | within the same 600, three for each set |
| The directory, the AppView, the relay, by a name of an app at their hosts | **nobody.** The server reads none there, and the proxy asks them only for what their own rules say. For who has a permission set the server may ask the directory, at most 200 times in five minutes | |
| This home's own public address, and private ones | **nobody.** As long as the proxy doesn't know the home's own address (section 3), no app's document is asked for, and `quick state` says `BUT NONE GETS IN NOW`. **It refuses one address, the one that it heard last.** If you have more public ones, a name could lead to another of them, at port 443 only. Whoever serves from such a place closes that port of the router to the inside first | |
| Anything but `GET` elsewhere | nobody. **On an instance that isn't connected this is less than before**: without OAuth its proxy has no rules, and any public host can be asked in any way | |

Whoever takes over the server's process could send out what it has, in the names and paths of such questions. Without OAuth a connected instance's proxy leaves no such way.

**What a stop does:**

- **The app is out at once**: its tokens are refused, and so is a new try, also with a query behind its address. A token that it had from this server for another one is good there for as long as it
  says, an hour at most. Accounts, passwords and the other apps stay as they are.
- What people had allowed the app stays in the store, and counts again if it is let in again. At `/account` each of them can end it for good.
- An app that means harm can come back under another address. `--stop all` is for that, or a list (below).
- The server starts again, and is away for some seconds. The settings change first. If the rest is cut off, `quick state` says what is missing, and the same command again goes on from there, or `quick
  mend`.

**What the server's log says about apps** (`docker logs NAME-server`, at most one line a minute): requests that got a 429 because too much was asked of others for apps, so a stranger may be keeping
new apps out; apps that have used up their own bound, where **the app that is named may be the one that somebody is after, and so its name there is no reason to stop it**; and accounts that have let
in apps 10 times within a day.

**Known: somebody with an account here and 25 to 29 addresses can keep people out of all apps**, for five minutes at a time and for as long as they go on with it. No token or grant ends by it. What
ends it at once is a list of the apps that may come. Taking that account down isn't enough by itself, as its apps count as used here until their grants would have ended (crates/server/OAUTH.md,
"Fetching what a stranger names").

**A list in place of any app**, for an instance that is connected: after `--stop all`, `deploy/quick apps --let https://HOST/PATH [ADDRESS OF ITS KEYS]` lets in this one and nobody else, and each
further one is added. The server refuses every other app before anybody is asked, and the proxy has a rule for each address and no other. `OAUTH_APPS` can also stand in the file for `quick open
--connected`, as such a list or as `any`. An app that has a server which signs needs the address of its keys too (`OAUTH_KEYS`), and one that asks for a permission set can't get in with a list, since
nothing lets that question out.

`deploy/check-connected --only apps` and `deploy/check-fence` try all of this against stand-ins, with sign-ins through the edge, cloudflared and the server's page.

## 11. Accounts with a DID in the PLC directory

An account has an identifier that stays the same, its DID. Nearly everybody's is a did:plc, an entry in the public directory at https://plc.directory that says which server has the account, under
which name (its handle), and by which keys. **Nobody can take an entry out again**, neither its owner nor you nor those who run the directory. So the server writes none by default, and a sign-up gets
the answer "This server makes no new DIDs in the PLC directory". To turn it on, on an instance that is open:

    deploy/backup-secrets ~/SOMEWHERE/secrets          # once, and not into the folder of a build. It is as secret as all accounts together
    deploy/quick plc --write ~/SOMEWHERE/secrets       # from now on whoever has an invite code gets one. The server is away for some seconds
    deploy/quick plc                                   # which directory, and the DIDs there that came from here
    $(deploy/quick env) deploy/check-plc               # as the settings say: PLC_WRITES=yes, to https://plc.directory, and no relay is asked to come
    deploy/quick plc --stop                            # nothing is written any more

`--write` refuses unless the file is a copy of the very secrets that the instance has, and the build has passed `deploy/check-connected --only writes` (line 17g). It doesn't connect the instance to a
relay or an AppView: that is `quick connect` (section 12), and until then posts go nowhere by themselves. An instance that was opened with `--connected` refuses it. An update takes the setting along,
and refuses a build that wasn't tried with it. `quick state` begins with `watched by process N: PATH/deploy/quick`: from then on use the scripts of that checkout or of a newer one, and no older ones,
whose watcher may know nothing of DIDs.

### Who can cause what to be written

| Who | What | How much |
|---|---|---|
| A stranger, without an invite code | nothing | A sign-up without a good code is refused before the directory hears of it. OAuth's page offers no sign-up. Only this machine can make codes |
| Whoever has an invite code | **one DID for each use of the code** (and one more if `back --lose-it` has taken the use back, below): the handle that they choose, the server's address, its rotation key, the account's public keys, and a recovery key of their own if they send one | Deleting the account gives the code no new use, and the DID stays in the directory. The handle is a text that they choose, and it stays too |
| The same, once they have an account, also with an app password | one more entry for each change of the handle, to another name below the server's or to a domain of their own that leads to the DID | 10 changes in five minutes and 50 a day for an account |
| The same, with what the directory's own tools can do (`signPlcOperation`, `submitPlcOperation`) | another server, other keys, or the DID's end | The first wants the account's own password and a code that the server mails, and an instance of `deploy/quick` sends no mail. The second takes only an operation that is signed already, so it needs the owner's own recovery key. Whoever has that can write to the directory without this server |
| An app that somebody signs in to by OAuth | nothing, by what apps ask for as a rule (`transition:generic`) | One that asks for `identity:handle`, and is let in with that, can change the handle. For the rest it needs `identity:*` and the code from the mail |
| Whoever takes over the server's process | whatever the rotation key can sign | 20 entries in an hour through the proxy. With the key in hand they can do it from elsewhere |

**The egress proxy doesn't trust the server.** It lets out reading at `https://plc.directory/`, and `POST https://plc.directory/did:plc:` with 24 letters behind it: no other path, no query, no other
method, and no more than **20 in an hour** (`PLC_WRITES_AN_HOUR`), for all accounts together. Then a sign-up fails. The proxy's log says `NO MORE THAN 20 WRITES`, and `quick state` how often that was. So somebody with an
account can keep new ones out for an hour by changing their handle again and again, and `docker logs NAME-egress` says who it was. A new proxy, as after `quick mend` or an update, begins to count
anew.

**The entry is the same as the reference's.** Line 17g compares the first operation of a DID with what the reference's library makes from the same input, member by member. Both name two keys of the
account, the one that signs its posts and one for encryption (`atproto_kem`), and the server's rotation key.

### What such an account can't do here

- **Its handle leads nowhere.** A handle such as `alice.NAME.trycloudflare.com` counts elsewhere only if that name can be found in the DNS, or answers with the DID. Cloudflare has an entry for
  `NAME.trycloudflare.com` and none for names below it, so others show the account as `handle.invalid`. Here, on this server, the handle works. Whoever has a domain can use that as the handle:
  `_atproto.example.com` as a TXT record with `did=THE_DID`. A named tunnel with `HANDLES` doesn't have this limit.
- **Nobody sees its posts elsewhere** as long as no relay knows the server, and Bluesky's app can't show anything, not even the account itself. Section 12 has what changes that.

### When the address is gone

A quick tunnel's name ends with its tunnel, also when the machine is started anew (section 5). The directory goes on saying that the account is at that address, and nobody answers there any more.

**Or somebody else does.** These names are Cloudflare's, and it doesn't say whether it ever gives one out again. If it does, whoever gets it answers as the server of all DIDs that still name it:
others would ask there for these accounts' posts, and other servers and apps would send people there to sign in, so whoever has the name could probably sign in elsewhere as any of them. Nobody can
choose such a name, so this can't be aimed at anybody. It ends for an account when its DID names another server, or has ended. **People should hear this before they get a code.**

The DID itself lives on: whoever has a key that is in its `rotationKeys` can write another server into it. **What the owner can do beforehand:**

- **Give a recovery key at the sign-up** (`recoveryKey` of `com.atproto.server.createAccount`, a `did:key:` whose private half stays with the owner). It comes before the server's in the list, so it
  can also undo what the server's key has done, within 72 hours. Bluesky's app has no field for it. Later the owner can add one with a code from a mail (`goat account plc add-rotation-key --first`).
  On a server that sends no mail you can do it for them: `deploy/ask --admin POST /operator/identity '{"did":"THE_DID","recoveryKey":"did:key:z...","send":true}'`.
- **Keep a copy of the data** while the server answers. Nobody needs to sign in for these:

      curl -o repo.car "https://NAME/xrpc/com.atproto.sync.getRepo?did=THE_DID"                # posts, likes, follows, the profile
      curl "https://NAME/xrpc/com.atproto.sync.listBlobs?did=THE_DID"                          # the pictures, one by one with getBlob

**Afterwards:** with the recovery key and that copy, make the account at another server with the same DID, bring the data there, and sign the operation that names the new server and its keys. The
tools for moving an account do these steps. The sign-up at the other server wants a proof by the account's signing key, which only the old server has: so first an operation by the recovery key that
names a new signing key of the owner's.

**Without a recovery key only you can help,** with the next part. The keys are in the volumes `NAME-data...` and `NAME-secrets`, and the rotation key also in the copy.

### The same accounts at another address

This goes for any server, whether it was a quick tunnel's or has a name of its own, and also for a planned move. The server has all keys, so it can say in the directory where its accounts are now. Each did:plc gets one operation, **which stays there for good**, and nothing else in it is new but the address, and the handle if that was below the old name.

1. The server runs under the new name, on the same data and with the same secrets, and is told the old one: `DIAMONDBACK_HOSTNAME=new.example.com DIAMONDBACK_HOSTNAMES_BEFORE=old.example.com` (several names with commas). **The old server has to be over before.** If these data are a copy, such as a restored backup or a folder that somebody has copied, and the server that they are from
   still runs, step 3 takes all accounts away from it: what people write there from then on nobody accepts any more, and it isn't here. So first `deploy/stop` there, and then the last copy. The setting alone does nothing. After a planned move leave the old name leading here for some days: sessions go on, and handles below it are still found.
   **For a quick tunnel's instance that is over, `deploy/quick again` does all of this step.** If its build is from before that command, `deploy/quick again FOLDER` takes a newer one, with the conditions of an update (section 5), and keeps a copy of the data as they were. For a named tunnel it is
   `HOSTNAME_PUBLIC`, `HANDLES` and `HOSTNAMES_BEFORE` in the settings.
2. Look what would be done. This sends nothing and changes nothing:

       deploy/ask --admin POST /operator/identities '{}'
       deploy/ask --admin GET /operator/identities                # until `state` is `over`. It lists each account that isn't as it should be, and why

   The answer to the first has `addressesBefore`: who answers at each old address now. `this server` is one that still leads here. **`another server` still goes by the old name itself. Then something is wrong**, and step 3 is refused. `nobody` or `something else` is as it should be after a tunnel
   has ended. With `not known` look yourself. It can't see a server that is only off for the moment, or that answers at no public address any more.

   Look at `counts`: `would change` should be nearly all of them. **`elsewhere` are accounts whose DID names another server. If that is an old name of yours, it is missing from the setting, and `alsoRanAs` says so.** They are never touched. `differs`, `locked` and `its owner's` (a did:web)
   are for their owners, whom you may want to write to: the answer has what is wrong with each.
3. Do it. It needs `DIAMONDBACK_PLC_WRITES=true`, **and a directory that heeds `If-Match`**. That is a header in which each operation of ours names the one that it follows on. Without it a directory could let ours undo a newer one that we haven't heard of, as when somebody has just moved away.
   `plc.directory` heeds it (looked at in December 2026), as does did-method-plc's server since version 0.3.1 of its API. A directory of another kind is refused, by a sign in its answers:

       deploy/ask --admin POST /operator/identities '{"send":true}'

   It goes on by itself after a restart. The server does about two accounts in a second, so 10,000 take an hour and a half, and the directory gets fewer than four requests a second for that. **But the egress proxy of `deploy/` lets out 20 operations in an hour.** With more accounts than that the round waits, and goes on when it may. `minutesLeft` in the answer has that in it. `PLC_WRITES_AN_HOUR` in the settings, and then
   `deploy/quick mend` (or `deploy/stop` and `deploy/start --public`), gives it more for that time. Those who use the server notice nothing of it. `POST /operator/identities/stop` stops it, `go-on` has it go on.
4. Others hear of each account at the new address, and a relay that is asked to come (`CRAWLERS`) reads there from then on. People sign in again in their apps if the old name doesn't lead here any more. Owners of a did:web change their document, and then
   `POST /operator/identity '{"did":"THE_DID","send":true}'` tells others.

With `docker/` it is `docker exec diamondback pds ask` in the place of `deploy/ask --admin`, and [DOCKER.md](DOCKER.md#another-address) has the rest.

### Another rotation key

If somebody may have seen it, or as a matter of course. (With `docker/`: [DOCKER.md](DOCKER.md#other-keys).)

1. `deploy/new-rotation-key FILE` (for a quick tunnel's instance with `$(deploy/quick env)` before it). FILE gets a copy of the secrets with the new key, before anything else has it, and takes the place of the copy that you have. The server starts anew, and signs for DIDs that don't
   know the new key yet with the old one. Without `deploy/`: the new key is `DIAMONDBACK_ROTATION_KEY`, and the old one `DIAMONDBACK_ROTATION_KEYS_BEFORE` (or both with `_FILE`). A key can be 64 hex digits, for secp256k1, or what `goat key generate` prints, for either curve.
2. Steps 2 and 3 above: each DID gets one operation with the new key in the place of the old. **Whoever has the old key can still change all DIDs until then.**
3. `deploy/new-rotation-key --done` takes the old one away, once the server finds no DID that still names it. **Keep the copy with the old key until then.** Then make a new copy.

What somebody with the old key has done before is a matter for the owners: only a key that stands before it in a DID's list can undo that, within 72 hours.

If somebody may have had the data, each account needs other keys of its own too: `'{"do":"rekey","send":true}'`. After a restart in the middle that one waits for `go-on`, as it would do harm in an old copy of the data.

### What the scripts do with the keys

A DID whose keys are lost can't be changed or ended by anybody, for ever. So once `quick plc --write` has run:

| | |
|---|---|
| `quick end` | is refused while there are such DIDs, but for `--now`. Then all stops, and data and secrets stay |
| The watcher | gives the tunnel six hours to come back, and not ten minutes. When it ends the instance, data and secrets stay. `deploy/guard` isn't for such an instance |
| `quick forget` | deletes nothing unless all DIDs are named: `--lose-keys-of DID,DID,...`. Without that it prints them. It also refuses if the secrets are there and the instance's folder isn't, as nobody knows then |
| `quick back --keep` | keeps all accounts, also those made since the update. The older build has to have passed line 17g too, or `quick plc --stop` comes first |
| `quick back --lose-it` | goes back to the data from before the update. **An account that was made since then is gone, with the key that signs for it, and its DID stays in the directory.** The command first says which ones, and does nothing until they are named: `--lose-it DID,DID,...`. People can sign up while somebody reads that. So it shuts the server and looks once more, and if there is anybody new it opens again, says who, and nothing is changed. If the server can't say whose accounts are in the data, all DIDs that came since have to be named, and those data stay, also after the next update (`$STATE/kept-VOLUME` says why). A code that was used since the update can be used again. Somebody who has changed the handle since then has the old one here and the new one in the directory, until they set it again |
| An update that fails | loses nobody: visitors wait until the new server is found to be well, so nobody can sign up in between |
| `quick plc --stop` | ends the writing. The server goes on reading the directory, as the documents of these DIDs are nowhere else, and everybody keeps their account. New sign-ups and changes of a handle get a 400. **If the command is killed before its end, the server may go on writing**: `quick state` says `THE SERVER THAT RUNS STILL WRITES`, and the same command again, or `quick mend`, finishes it |

`quick` writes down the DIDs in the instance's folder (`dids`), from the proxy's log and from the server's list of accounts, once a minute and before it takes a proxy away. That list only grows. If it
can't be read or written, as on a full disk, it stays as it was, the log says so, and `end`, `forget` and `back --lose-it` refuse. A line says `there`, or `maybe` when the answer didn't come or was an
error of the directory's: then only the directory knows (`curl https://plc.directory/THE_DID`). **A proxy that is taken away by hand, with `docker rm`, takes up to a minute of that with it.**

**If the directory is away, or refuses:** the sign-up fails with a 500, there is no account, and the code is still good. A change of the handle fails with a 502, or with a 400 if the directory has
refused it, and the old one stays. Where the directory may have written the DID all the same, the server tries to end it some minutes later, which is one more entry if it was there. **If the server is
killed in the middle of a sign-up**, the directory can have a DID that has no account. The server's log names it at the next start, and `quick plc` has it. It costs nobody anything, and nobody has to
do anything about it. (The log speaks of `DIAMONDBACK_END_DIDS`. Leave that, unless you are sure that these data are no older copy: an end can't be taken back.)

## 12. An instance that is open, connected to Bluesky

Section 9 is about an instance that begins connected, for one account. This is for one that is open already, with people on it:

    cat ~/SOMEWHERE/network                          # two lines, and nothing else but remarks
    APPVIEW=did:web:api.bsky.app
    CRAWLERS=https://bsky.network

    deploy/quick connect ~/SOMEWHERE/network         # from now on. The server is away for some seconds
    deploy/quick connect                             # what it is now, and how many requests have come
    $(deploy/quick env) deploy/check-plc             # as the settings say: PLC_WRITES=yes, to https://plc.directory, and https://bsky.network is asked to come
    deploy/quick connect --stop                      # takes it back

It wants an instance where people get a DID (`quick plc --write`), and a build that has passed `deploy/check-connected --only joins` (line 17h). It changes no data, no secret, no name and nobody's
session. OAuth and the writing of DIDs stay as they are. If it is cut off, `quick state` says what isn't as the settings say, and the same command again or `quick mend` finishes it. An update takes
the setting along, and refuses a build that wasn't tried with it, and so do the ways back.

**What it can't take back:** whoever has heard of the accounts here goes on knowing them. `--stop` ends what the server asks others. The relay goes on reading, as anybody may who knows the address. So
`quick state` says `others know of the accounts here` from the first `connect` on, for good.

### What people have then

Whoever signs in to Bluesky's app **chooses the provider first**: "Custom", and the server's address, `NAME.trycloudflare.com`. Then the handle or the DID, and the password. Without the provider the
app looks for the handle, doesn't find it (section 11), **and sends the password to Bluesky's own server.**

| What | How it goes |
|---|---|
| Signing in, staying signed in, a new session | here |
| Preferences, posts, pictures, likes, reposts, follows, blocks, lists, the profile, app passwords, a copy of one's data | here. Others see it as soon as the relay and the AppView have it |
| Timeline, feeds, threads, profiles, search, notifications, bookmarks, drafts, muting, trends, suggestions, a phone's registration for notifications | the server hands them on, with a token of the account's |
| Videos | the app takes a token from here, sends the video to Bluesky's own service for videos, and that brings it back here. The checks try the token only |

What doesn't work:

- **Direct messages.** They are for another service, which the app names in a header (`atproto-proxy`), and the server passes nothing on to any but the one AppView: `this server doesn't pass requests
  on to that service`.
- **Reports, and the inbox for answers from moderators**, for the same reason. So **nobody can report anything from here.** And what feeds want to know of their readers ("show more like this").
- **The handle shows as invalid** (`handle.invalid`), for the reason in section 11. The account works all the same, and can be found by its DID. A handle at a domain of one's own shows as it should.
- **What was written before the relay read here**, and the accounts that have written nothing since: see below.
- **Whatever needs a code by mail**, as an instance of `deploy/quick` sends none: a new e-mail address, a lost password, the end of the account from within the app.
- **More than 100 accounts, 50 events in a second, 2,600 in an hour or 21,000 in a day**, of all accounts together: that is what Bluesky's relay takes from a new server, by its documentation. What is
  beyond that may be seen later, or not at all.

### Accounts that were here before the relay

The relay begins with what happens after its first contact, and the AppView knows an account only from what the relay hears. So **an account from before that isn't there for others, and not for the
app either: its own profile is a 400.** Its next post, like or change of the profile makes it known, but not what it wrote earlier. On an instance that no relay has ever read, `connect` doesn't bring
one by itself: the server asks it to come after the next event, and that very event is lost to others too.

So after `connect`, look at `quick state`. If it says `0 requests under way`, nobody reads yet. Then, and also for an account that is older than the relay's first contact, an event can be made without
its owner, by giving the account the handle that it has already:

    $(deploy/quick env) deploy/ask --admin POST /xrpc/com.atproto.admin.updateAccountHandle '{"did":"THE_DID","handle":"THE_HANDLE_THAT_IT_HAS"}'

Once for any account, then wait until `quick state` shows a request under way, then once for each account that others don't know. It writes nothing in the directory, and nobody is signed out. The
relay and the AppView then hear of the DID. An AppView may still show the profile only after the account's next record: the stand-in in the checks does so.

### Whom the server asks, and who can make it

| Asked | By strangers | By whoever is signed in, with a password, an app password or an app |
|---|---|---|
| AppView | **nothing at the host that APPVIEW names.** What isn't here is looked up for nobody who isn't signed in, and no app's document, keys or permission set is read there. **At any other host they still can, with OAuth on** (section 10): 100 times in five minutes for each host, and 600 in all | everything that the app shows: one question for most requests, and up to six for some while a new post is on its way. **At most 600 in five minutes for an account, from however many addresses, and 1,500 for all together, of which the last 300 are for accounts that have asked less than 60 times.** Handles and records that aren't here are asked for without an account's name: at most 200 of those for all, and one account can use them up |
| Relay | whoever reads the firehose for 20 minutes and leaves has it asked to come, 6 times in an hour at most | the request to come, after an event, once in 20 minutes at most, and some more after a start or when somebody has left who read the firehose for long. Never more than 8 in an hour, however often either happens. The egress proxy lets 10 through, whatever the server does |
| Directory, and any other host | as in sections 10 and 11 | the same |

**All of it comes from your address.** If Bluesky thought it too much and blocked the address, everybody behind it would be without Bluesky, and not only this server. **Bluesky publishes no number for
the AppView**, only that its limits are generous. 3,000 in five minutes for an address is what it says of its own servers for accounts. So the egress proxy stops at half of that, and doesn't trust the
server for it: it counts each question to a host whose rule is for all of `/xrpc/`, by the account that the token names. A new proxy, as after an update, begins to count anew. **That is about the one
host that APPVIEW names.** Whoever had taken over the server could still ask any other host as often as they like.

**What people notice of the ceiling:** a 429, as from the AppView: `This server asks for no more just now. Try again in some minutes`. The app can't load anything new then. When the 200 without a name
are used up, a handle that isn't here can't be looked up, and that says `Unable to resolve handle`. Signing in, posting and preferences go on. 600 are two each second for five minutes: somebody who
only uses the app doesn't get there, and a program does. When 1,200 are gone, those who have asked 60 times wait, and the others have the last 300.

**To see how much it is:**

    deploy/quick connect        # VIEW: 412 questions since the last such line, 0 refused here, 0 answered with 429 or 403. In the last five minutes most were for did:plc:...: 390

The proxy's log has that line each five minutes, if there was anything, and `quick state` shows the last one of each host. If nobody has had half of their share, it says `nobody had more than` and the
number. When the ceiling was reached, both say `THE CEILING WAS REACHED`, and for whom. `no name` stands for the questions without an account's name. The line before it is of the tunnel: all requests
that have come in since it began, whoever they were for.

**If Bluesky answers with a 429 or a 403, or doesn't answer this address any more:** `deploy/quick connect --stop`, at once. From then on nothing goes there, everybody keeps their account and their
session, and the app can't show anything until it is connected again. A 429 usually ends by itself. If nothing at your address reaches Bluesky an hour later, the address is blocked, and only Bluesky
can lift that. An account that asks too much again and again can be shut out, and let in again with `false`. Others hear of both, and don't show it meanwhile:

    $(deploy/quick env) deploy/ask --admin POST /xrpc/com.atproto.admin.updateSubjectStatus '{"subject":{"$type":"com.atproto.admin.defs#repoRef","did":"THE_DID"},"takedown":{"applied":true}}'

**No other host can send the server there.** A handle's file (`/.well-known/atproto-did`) may be somewhere else, and the proxy follows up to five redirects for it. But not to a host that has a rule of
its own, as the AppView, the relay and the directory have: that would be a question that nobody had counted.

## 13. Spaces

A space holds records that only some may read. `DIAMONDBACK_SPACES=true` lets accounts have them, and it's off if nobody sets it. The scripts here have no setting of their own for it, so it goes into `SERVER_ENV`. crates/server/DESIGN.md, "Spaces", has the reasons for what follows, and docs/SURFACE.md each method.

**What it opens.** Whoever has an account here can make a space, and say that anybody may read it or write in it. Then strangers can

- have the server ask for the DID document of whoever they say they are, for the keys of their app, and at a server of their own whether it wants to be told of writes. So the egress proxy has to let the server ask any public host. One that has a list of hosts lets nobody in from elsewhere;
- be told of each write in a space that lets them read, up to 200 servers for each space, 64 requests at a time for the whole server;
- write one row each in a public space's list of writers, up to 50,000 of them.

How much of that is one stranger's, and what keeps one from taking what others need, is in DESIGN.md's tables.

**What you can see.** The admin password reads every account's own repository in a space, as it reads all that is public, and nothing else reads it: no moderation service, no AppView, no relay, no app password. The log says neither who writes where nor who reads what, only numbers of accounts when something goes wrong. **Whoever has the data folder has all of it**, as
with everything else here: nothing in it is encrypted.

**Pictures that have to go.** A record in a space can't be taken down by itself, only the whole account. A file can: `com.atproto.admin.updateSubjectStatus` for a blob works for whoever knows its CID, also if only a record in a space names it. The moderation service hears for a CID that it names whether the account has that file. That is meant, so that known unlawful
pictures can be found and taken down wherever they are. It doesn't hear which space it is in.

**Accounts from elsewhere.** Whoever reads in a space checks it with a key that the writer's DID document has (`#atproto_kem`). Every account here has one, and puts it there when it signs up or moves here. An account that came before its server knew of such keys may have none in its document, and then nobody can check what they get. `POST /operator/identities` with
`"do": "publish"` puts it there for all whose DIDs this server may change (section 11), and `internal.pds.checkSpacesMigration` says of one account whether it's there.

**Off again.** If you turn it off later, nobody can read what is in spaces here, also not their owners, until it's on again. Nothing is lost. Other servers are told nothing meanwhile, and what they should have heard ends after one to three days; they find it out by asking. An older program that knows nothing of spaces can lose a file: section 5, "An update of a quick
tunnel's instance".
