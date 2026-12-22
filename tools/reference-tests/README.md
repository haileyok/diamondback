# The reference's own tests, asked of diamondback

The reference PDS has tests that start it and talk to it with its own client: `packages/pds/tests` of [atproto](https://github.com/bluesky-social/atproto). Here they get diamondback instead, and the
number of those that pass is a score. The rest of their network stays as it is: the PLC directory's own server, and for some of them the AppView and the moderation service with a Postgres.

```bash
REFERENCE=../atproto tools/reference-tests/run.py PROGRAM                               # ten minutes at most, six workers
REFERENCE=../atproto tools/reference-tests/run.py PROGRAM --only handles sync/          # some files
REFERENCE=../atproto tools/reference-tests/run.py PROGRAM --control                     # the same tests against the reference itself
```

PROGRAM is any build of the server (docs/WORKING.md, "Building"). Everything runs in a network that has loopback and nothing else, in which a Postgres and a Redis stand. So you need Docker without
root, or a user who may enter its networks, and the images `postgres:14.4-alpine` and `redis:7.0-alpine`.

**The checkout** needs Node 24 and pnpm, and has to be built with what its tests use. We have run it with commit `941254a`. Nothing is written into it later:

```bash
git clone https://github.com/bluesky-social/atproto ../atproto && cd ../atproto && git checkout 941254a
corepack enable && pnpm install --frozen-lockfile && pnpm build
```

The tests themselves aren't in this repository. What is here:

| | |
|---|---|
| `setup.mjs` | puts `server.mjs` in the place of `TestPds.create`, through which every test gets its server |
| `server.mjs` | starts the program with the settings that the test asks for, and answers for the reference's `ctx` as far as somebody outside can know: its settings, its mails, the keys that a DID's document names, what an administrator or the account itself could ask for |
| `way-out.mjs` | the egress proxy of this network. Our server asks only for `https` and for names, so `http://localhost:1234` is `https://port1234.network.dev` for it |
| `sign-in.mjs` | an app that somebody here lets in on our page, with the reference's own client library. The tests of spaces only tell the reference's verifier whom an app acts for and with which permissions, and here such an app signs in |
| `cuts.mjs` | 53 places in 21 files where a test looks into the reference's database, or at the words of a mail, before it goes on, or signs with a key that only a server has. They are left out or asked from outside, and the rest of the test runs as it is |
| `verdicts.txt` | why each of the others doesn't pass: it looks inside, it is about something that we don't have, we differ on purpose, or we ought to do it and don't |

**What the number says.** A test counts as one that can be asked if it isn't about the reference's inside, and not about a setting that we have no counterpart for. A test of which nobody has said why it fails makes `run.py` end with 1. When one passes that `verdicts.txt` still
excuses, it ends with 2, so the list can't go stale.

**Spaces** have three servers in one network. Ours answers a write in a space before the server of the space's authority has heard of it (crates/server/DESIGN.md, "A write, as one batch"), and the reference after that. The tests go on as if it had heard, so `way-out.mjs` holds the answer back until it has. Two tests wait for
the server to try something once more, which takes up to a minute.

A new test needs nothing from here if it only talks to the server. If it fails with `LOOKS_INSIDE: ctx.something`, either `server.mjs` can find that out from outside, or `cuts.mjs` can leave the statement out, or it gets a line in `verdicts.txt`.
