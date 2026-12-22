# Accounts that move, with the tools that people use

`run.py` has two servers of ours, a reference PDS, a PLC directory, a relay, and somebody who follows the network through it. Accounts move from one server to the other and back, with the tools that people take for that. When a move is over it is
looked at from all sides: each record, blob and preference, the type of each file, the DID's document, the handle, sessions and passwords, who is active and who isn't, what the relay and the one behind it think, and a post that is written afterwards.

```bash
REFERENCE=../atproto INDIGO=../indigo MOOVER=../pds-moover tools/moves/run.py PROGRAM                # all of it. Half an hour
REFERENCE=../atproto INDIGO=../indigo tools/moves/run.py PROGRAM --only "with goat" "and back"       # those with one of these texts in their name
tools/moves/run.py --list
```

PROGRAM is any build of the server. You need Docker without root, or a user who may enter its networks, with the image `redis:7.0-alpine`, of which only the network is used. Then Go, Node 24, `goat`, `curl` and `jq` on the `PATH`, and

| | |
|---|---|
| `REFERENCE` | a built checkout of [atproto](https://github.com/bluesky-social/atproto), as for [tools/reference-tests](../reference-tests/README.md) |
| `INDIGO` | a checkout of [indigo](https://github.com/bluesky-social/indigo), of which the relay is built |
| `MOOVER` | if those moves should run too: a checkout of [PDS MOOver](https://tangled.org/baileytownsend.dev/pds-moover) after `pnpm install`. Chromium is the one of the reference's puppeteer |

**Nothing gets out.** All of it runs in the network of a container that has loopback and nothing else. `internet/` is everything that is outside of the servers: names, certificates of an authority of its own, a mail server, and a proxy in front of
each server that may be far away, or take no more than so many bytes, or lose its patience.

| | |
|---|---|
| `run.py` | the moves, and what has to be so afterwards (`look`) |
| `network.py` | the box, the servers, and how to ask them |
| `script.mjs` | the script of Bluesky's documentation, and what Airport does differently |
| `moover.mjs`, `moover-page.ts` | PDS MOOver's own code in Chromium, on a page of another origin, that signs in at the old server by OAuth |
| `code.py` | the code from the last mail |
| `others.mjs` | the PLC directory's own server, and the follower, which believes nothing that isn't signed with the key in the DID's document |
| `internet/` | see above |

The moves that are called "the page" type in the commands of [docs/MOVING.md](../../docs/MOVING.md) as they stand there. So whoever changes that page finds out whether they still work.

A run that finds nothing leaves `$DIAMONDBACK_WORK/moves/report.txt`. If something was wrong, or with `--keep`, all states, mails and logs stay in `run` beside it, and `requests` there has each request with its answer's status, size and time.
