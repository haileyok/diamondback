# Accounts that move, with the tools that people use

`run.py` has two servers of ours, a reference PDS, a stand-in for bsky.social with two PDSs behind it, a PLC directory, a relay, and somebody who follows the network through it. Accounts move from one server to the other and back, with the tools that people take for that. When a move is over it is
looked at from all sides: each record, blob and preference, the type of each file, the DID's document, the handle, sessions and passwords, who is active and who isn't, what the relay and the one behind it think, and a post that is written afterwards.

```bash
REFERENCE=../atproto INDIGO=../indigo MOOVER=../pds-moover tools/moves/run.py PROGRAM                # all of it. Half an hour
REFERENCE=../atproto INDIGO=../indigo tools/moves/run.py PROGRAM --only "with goat" "and back"       # those with one of these texts in their name
REFERENCE=../atproto INDIGO=../indigo tools/moves/run.py PROGRAM --only "a million records: ours to second"   # minutes, so these run only if they are asked for
REFERENCE=../atproto INDIGO=../indigo COCOON=../cocoon tools/moves/run.py PROGRAM --only cocoon                 # from cocoon and to it. Forty minutes
tools/moves/run.py --list
```

`RECORDS` says how many records the large ones have, if it isn't a million, `NODE_OPTIONS_THERE` is what the reference gets as `NODE_OPTIONS` in them, and `AT_ONCE` says how many accounts move one after the other in "at once".

PROGRAM is any build of the server. You need Docker without root, or a user who may enter its networks, with the image `redis:7.0-alpine`, of which only the network is used. Then Go, Node 24, `goat`, `curl` and `jq` on the `PATH`, and

| | |
|---|---|
| `REFERENCE` | a built checkout of [atproto](https://github.com/bluesky-social/atproto), as for [tools/reference-tests](../reference-tests/README.md) |
| `INDIGO` | a checkout of [indigo](https://github.com/bluesky-social/indigo), of which the relay is built |
| `COCOON` | if those moves should run too: a checkout of [cocoon](https://github.com/haileyok/cocoon), another PDS, which is built from it. It needs a C compiler, and `openssl` for the YubiKey |
| `MOOVER` | if those moves should run too: a checkout of [PDS MOOver](https://tangled.org/baileytownsend.dev/pds-moover) after `pnpm install`. Chromium is the one of the reference's puppeteer |

**Nothing gets out.** All of it runs in the network of a container that has loopback and nothing else. `internet/` is everything that is outside of the servers: names, certificates of an authority of its own, a mail server, and a proxy in front of
each server that may be far away, or take no more than so many bytes, or lose its patience, or not say how long an answer is, or send whoever wants a file to another address.

| | |
|---|---|
| `run.py` | the moves, and what has to be so afterwards (`look`) |
| `network.py` | the box, the servers, and how to ask them |
| `script.mjs` | the script of Bluesky's documentation, and what Airport does differently |
| `moover.mjs`, `moover-page.ts` | PDS MOOver's own code in Chromium, on a page of another origin, that signs in at the old server by OAuth |
| `code.py` | the code from the last mail |
| `devices.py` | an authenticator app and a YubiKey, for those servers that take codes from one: cocoon does |
| `entryway.mjs` | the stand-in for bsky.social, see below |
| `others.mjs` | the PLC directory's own server, and the follower, which believes nothing that isn't signed with the key in the DID's document |
| `internet/` | see above |

**cocoon** is asked by the same moves as the others, and has some of its own: signing in with an authenticator app, a YubiKey or a backup code, an account that it has made for a program, one that comes from elsewhere and moves on, one with 200,000 records and 2,000 files,
and a move that is broken off after each step and begun anew. Not every version of it can do all that these ask for, so there some end as WRONG. Each says at which request.

**bsky.social** is one name for many PDSs: people sign up and sign in there, and their data are at one of those. Bluesky's program for that isn't public, so `entryway.mjs` is made of what is: what the reference as a PDS sends to an entryway and takes from it, the reference's own accounts, mails, second factor and page for apps, and what
Bluesky has written about it (the links are at the top of the file). The PDSs behind it are the reference with the settings for that. Where it had to choose, a comment says "a guess". So these moves show that our side, the tools and MOVING.md do the right thing if bsky.social does what is said of it, and not what bsky.social does. In here it has its real name, and
so has `plc.directory`, as tools and the page name them. Both lead to this machine, as all other names do.

The moves that are called "the page" or "by the page" type in the commands of [docs/MOVING.md](../../docs/MOVING.md) as they stand there. So whoever changes that page finds out whether they still work.

A run that finds nothing leaves `$DIAMONDBACK_WORK/moves/report.txt`. If something was wrong, or with `--keep`, all states, mails and logs stay in `run` beside it, and `requests` there has each request with its answer's status, size and time.
