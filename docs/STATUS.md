# Status

What works, what is proved, what is only tested, and what is known to be wrong or missing.

- [Crate by crate](#crate-by-crate)
- [What works](#what-works)
- [What is proved](#what-is-proved)
- [What a planted bug says](#what-a-planted-bug-says)
- [What is tested](#what-is-tested)
- [Known faults and limits](#known-faults-and-limits)

## Crate by crate

"Tests" are those under rustc, in debug mode, with bounds and overflow checks everywhere. Rattle's own build has such checks only in modules of the Rust dialect, or everywhere but in `encoding` with `--checked`
([WORKING.md](WORKING.md), "Building"). Most of the tests compare with vectors that other programs made.

"Specs" says how many declarations antt accepts in the crate's `specs/`, none with a hole (`tools/check-specs.py`). They are definitions, statements and lemmas. That they are accepted says nothing about our code. The last column does.

"Proved" means that `tools/rattle/prove.py CRATE --final` says so. The compiler has then accepted a proof for each function, and no file of ours in the crate has an axiom. A trial, which is what `prove.py` runs without `--final`, isn't a
proof of the crate ([WORKING.md](WORKING.md), "Proving").

| Crate | Tests | Specs | What is proved of the code |
|---|---|---|---|
| encoding | pass | 304 | **proved**, all 26 functions |
| cbor | pass | 286 | **proved**, 34 of 35. The other one prints an error for a log (`Debug`), has no contract, and is only shown to be safe |
| car | pass | 75 | **proved**, 8 of 9, and the ninth is a `Debug` too |
| hash | pass | 257 | **proved**, all 46: SHA-256, SHA-1, HMAC with either, PBKDF2 and the keyed tag |
| curve | pass | 409 | **not proved.** 134 of 173 pass their trial. 16 have no contract. Of the other 23 it is shown that they don't overflow or leave their arrays, but not that what they return is right: the inverses, the formulas for adding points, and multiplying one. [curve/DESIGN.md](../crates/curve/DESIGN.md) has the list, and what each one takes |
| password | pass | 141 | **proved**, all 18 |
| factor | pass | 115 | **proved**, 21 of 22. The other one says for the log why an answer is worth nothing |
| syntax | pass | 351 | **proved**, all 93 |
| token | pass | 166 | **proved**, 29 of 32. What `milliseconds` and `expires` return isn't said, nor `Debug` |
| mst | pass | 2,061 | **proved**, all 79 |
| repo | pass | 692 | **proved**, all 18 |
| json | pass | 1,544 | **proved**, all 102: 97 have a contract and 2 go by their trait's. 3 that write error messages have none, and are only shown to be safe and to end |
| lexicon | pass, against the reference's own answers to 1,319 records, 12,084 queries and 4,822 bodies | 463 | **proved**, all 94: 81 have a contract, and 13 in `load.rt` have none. What is left open: whether a schema is what its document says |
| http_wire | pass | 951 | **proved**, all 56. What the contracts leave open: why a head is refused, and whether at once or only at the limit |
| store | pass, with a disk that crashes, tears, fails, fills up and changes bytes, and on real files | 2,482 | **proved**, but that says less here than for the others: 342 of its 892 functions have a contract and do what it says, and the others have none. Of these, the ones in the plain modules are shown to be safe. In those of the Rust dialect an overflow or a bad index isn't ruled out, and stops the program with a panic |
| space | pass | 371 | **proved**, but that says less here than for most others: 69 of its 190 functions have a contract and do what it says, those of the set hash, and of archives in general and of a repo's. The other 121, among them all of tokens, MACs and signed requests, have none. They are shown to be safe and to end, whatever a stranger sends |
| gzip | pass | 124 | **not proved.** 14 of 114 passed a trial |
| http | pass, also against real sockets | - | no contracts |
| cipher | pass, against vectors that OpenSSL made | - | no contracts |
| backup | pass. `tools/backup` has the tests with whole servers, see below | 73 | **proved**, but that says less here than for all others: 24 of its 437 functions have a contract and do what it says, those that decide whether a restore may say that nothing is missing. The others have none. [backup/DESIGN.md](../crates/backup/DESIGN.md), "What is proved, and what isn't", has what that comes to, and what it takes for granted |
| oauth, server | pass | - | no contracts |
| say, diamondback | pass. The first writes the log, the second is the program with its settings and its signals | - | no contracts, but for one small function |

This table is about what the code does. That the whole program can't read or write memory that isn't its own is another proof. It is about the bytes of one file, and covers all crates: [MEMORY-SAFETY.md](MEMORY-SAFETY.md).

## What works

- **All 112 methods of the reference** (`tools/surface/counts.py`): the 26 of M1, the 53 of M2 ([ARCHITECTURE.md](ARCHITECTURE.md), "Milestones") and 33 that came later: 29 for spaces and the four of `internal.pds.*`. [SURFACE.md](SURFACE.md) has them one by one, and where we differ from the reference on purpose.
- **Spaces**: records that only some may read, in all three kinds of policy, with syncers that are told of writes, credentials, and files with which a space and a repository of a million records moves. It's off unless `DIAMONDBACK_SPACES` says otherwise. [server/DESIGN.md](../crates/server/DESIGN.md), "Spaces", says what is private and what each stranger can have us do.
  All of that is tested, and none of it proved. It has never been used with a server that isn't a stand-in or the reference.
- **OAuth is whole**, also for apps that sign with a key of their own, with permission sets, with permissions for spaces where those are on, and with a page where people see which apps have access and end it. It's off unless `DIAMONDBACK_OAUTH` says otherwise.
- **Accounts for automated agents**: somebody whom the operator names makes them for programs of their own, by a method that cocoon had first. Each says in its DID whose agent it is, and can't change that. It's off unless `DIAMONDBACK_AGENT_PRINCIPALS` names somebody. None of it is proved.
- **An account of any size can move here**, active or not, and it has the old repository or the new one at any moment. A million records, 353 MB, take 8 s of processor time and 121 MB of memory, and six million, 2.1 GB, take 53 s and 232 MB (`tools/import`). A file may have 5 GB, unless the operator says something else. The file may come in pieces, past a proxy that takes 100 MB at once, over a line that breaks and through restarts of the server (`tools/surface/pieces.py`: 26 kills and 20 breaks). Or this server fetches it from the old one, with the pictures, where the operator allows that (`tools/surface/pull.py`: 14 kills and 3 breaks).
- **A blob may be as large as the operator allows**, such as the 300 MB that a video in a post may have. One of more than 8 MiB goes into a file as it comes, and takes 12 MB of memory, coming and going (`tools/surface/large_blobs.py`: 78 checks, 32 kills). An account that sends more than two at once has the others wait for up to 25 s. By itself the limit is 5 MB.
- **A server can move to another name**, and get another rotation key, with all its accounts: the operator has their DIDs say so, one after the other, and looks first at what would be done. Accounts can get other signing keys. An owner can have a recovery key.
  [PUBLIC.md](PUBLIC.md), section 11, says how, and [server/DESIGN.md](../crates/server/DESIGN.md), "Another address, and other keys", what can go wrong on the way and what is done about it.
- **It has been used with Bluesky's relay and AppView.** They understood what it sent. That says nothing about load or about days.

- **Backups** while it runs, to a folder or a bucket, and a restore from them: [BACKUPS.md](BACKUPS.md).

What isn't there: TLS, and any system but Linux on x86-64.

## What is proved

All proved functions end, and none reads or writes outside its memory or overflows, as long as a caller keeps their `requires`. A contract says only what it says. Whether it is the right one is for people and for the tests to judge.

**What the proofs rest on** is the contracts of the crates below. curve isn't proved, and token, repo and space take it at its word. So "a token that verifies was signed" and "the commit is signed" aren't proved from the ground up. The hashes are.
So password rests on nothing of ours that is unproved: `verify_password` says yes exactly when the specs of that crate do (`Accepts`: scrypt with the reference's parameters, spelled out there).

### What others can be sure of who listen to us

When someone writes a post, changes it or deletes it, their account gets a new commit, and everyone who listens is sent one message about it: a list of what changed, and a file with
the parts of the account's data that show it. A listener needn't believe the list, since they can check it against the file and against what they know already. Three theorems say what they have then (crates/repo/specs: `Listener.antt`,
`History.antt` and `Frames.antt`, about 120 lines each, to be read; the proofs are in `Lemmas/`):

1. **One commit.** Take a listener who knew all of the account's records before a commit of ours. If our file passes their checks together with the list that they were told, that list is right: it has each record that changed and
   no other, and the file has the content that was written last. Whatever list they were told: with one entry too few, one too many or a wrong one, the checks fail. And with the true list they pass.
2. **A whole history.** Whoever followed an account from its first commit on, through any number of commits, has exactly the account's records: none is missing, none is too many, and each has its content.
3. **From the bytes alone.** They need nothing for that but the bytes of our messages. Two different messages never have the same bytes, so nobody can read from them another number, time, account or list than the one that
   we sent. (That holds for messages whose numbers and lengths the format can say, below 2^63 and 2^64. Beyond that it is false, and proved to be.)

What these three leave open:

- **The signature.** That a signature which our code makes also passes a check of it isn't proved: that takes the mathematics of the curves. The theorems assume it where they say that a true commit passes. What a listener learns from
  one that passed doesn't rest on it. Nor do they say that nobody else can sign for the account: they are about messages that came from us.
- **The names of blocks.** Each piece of data is named by its SHA-256 (its CID). The theorems assume that no two of the pieces in question have the same one. Nobody knows two that do, and nobody can prove that there are none.
- **The order of the commits' numbers.** Listeners also check that each commit's `rev` is higher than the one before. That is proved for an account whose `rev`s were each picked with `rev_after` (crates/syntax), which gives a higher one
  or says that there is none. What stays open is that the server really calls it with the last `rev` of that account.
- **The listener's program.** What a listener checks is written down in our own words (`Checks` and `Agrees`). It isn't the code of any relay, and one that checks less learns less.

A history also leaves out a listener who missed a commit (they notice, but need the whole repository again), an account that changes its key, and an import of a whole repository. And the theorems start
from what the contracts of `apply` and `commit_event` in crates/repo promise. That the server asks for the right writes, that the store gives back what it was given, and that every message goes out once and in order, isn't part of
them: for that there are the tests of those crates, and what is said of the store below.

They aren't about nothing: an example account's first three commits (a post; that post changed and a second one; the first one deleted) are computed in the proofs and meet every condition. What the program sent for these three, when
rustc had built it, is the same byte for byte (`Lemmas/Program.antt`; tools/tree/tests/examples/three_commits.rs prints it). And 22 wrong statements beside the theorems are proved false: a list that lacks an entry, a file that lacks a
block, a commit that was missed, a message that names another account, a `rev` that is used twice, and so on (`Lemmas/Refused.antt`, `Lemmas/Sent.antt`).

### Trees and commits

All 20 claims in the two `Promises.antt` of mst and repo are proved. Among them: changing the tree is changing the map, also with only some of the nodes at hand; equal roots mean equal maps; a key's proof can't show a wrong value; and a
relay that checks an event as `Accepts` says accepts every true one, and no false one. What is said about equal roots, wrong values and false events assumes that no two of the blocks in question have one CID. The definitions agree with
9,858 facts from vectors that others made, and each of 20 definitions made wrong on purpose is refused (`tools/tree-specs/check.py`).

### The formats

- **encoding, cbor, car:** different values never have the same bytes, and what is written is read back.
- **json:** `parse` and `parse_body` take exactly the texts that the grammar takes, within the limits on depth and items, and what they return is the document that the grammar reads, with members in JavaScript's order. The same goes for the
  conversions from and to atproto's CBOR, and for what is written. Which error a refused text gets, and where, isn't in it. The vectors compare that with the reference.
- **lexicon:** for a schema that has been read, whether a record, a query or a body follows it, and with which words it doesn't, is what the specs say, written down from the reference. That the schema is what its document says isn't in it.

The specs of json and lexicon are to be read without their `Lemmas`.

### Permissioned spaces

`crates/space` is what they need below the server. Its `specs/Promises.antt` has eleven claims, to be read, all of them proved in `Lemmas/` and joined to the program's own functions by their contracts:

- **The set hash of a repo's records says which there are, and nothing of how they came.** Records in any order have one hash, `remove` undoes `add`, and the hashes of two sets add up to that of both. What the code computes is
  what the specs say: BLAKE3 with 2,048 bytes of output, eight blocks at a time in vectors, 1,024 lanes, the state's bytes and the digest. The specs' BLAKE3 has seven vectors of its own, some from the reference's library.
- **An archive that we take as whole is whole.** When the reader of a repo's archive says that this is the end, the bytes that came were an archive with exactly the records that it gave, in the order of their paths and each path once,
  and the commit in it has the digest of their set hash. So a record that was left out, added or changed on the way is always found, as long as nobody finds two sets with one digest.
- **What is written is read as the same.** For any archive within the limits, cut into pieces of any size, the reader never says no, what it gives is what was written, in order, and at the end that is all of it.

What that leaves open: which paths, records and commits the reader of a repo refuses (the last claim is about archives in general, not about what a repo's may have), the reader of a space's own archive, and everything about tokens, MACs and
signatures. For those there are the vectors.

### Signing in with a YubiKey

If an account has a YubiKey, its own password alone doesn't let anybody in. `crates/factor` decides that, in a function that all ways in go through, and its `specs/Promises.antt` has ten claims about it, to be read, all proved and joined to the program's own
functions by their contracts: that it takes a touch of one of the account's own keys, which Yubico confirmed in an answer with its signature to this very question, and which wasn't used here before; that this holds too if the server isn't set up for YubiKeys or no
answer comes; and that without the right password the result is the same for every account.

**The proof ends at that function.** That the server gathers the right facts, that of two sign-ins at once only one gets in, and that the store keeps the keys, is tested and not proved. [factor/DESIGN.md](../crates/factor/DESIGN.md), "Where the proof ends", has the whole list.

### HTTP

Two theorems about what a client can send us (crates/http_wire/specs, `Bodies.antt`, `Inbox.antt` and `ReadFrames.antt`, to be read, with their proofs in `Lemmas/`):

1. **Where a body ends, and the next request begins.** However the network cuts what a client sends into reads, the program finds the same body and the same end: of a body with a `Content-Length`, of one in
   chunks, and of none. What comes behind that end is never taken for a part of it, nor a part of it for what comes behind. Request smuggling lives on the opposite. Among the five claims is one from the
   request's first byte on (`EachRequestIsFound`): if a client writes a request as RFC 9112 says, and then anything at all, then the head that we read is the one that was sent, the data is its data, and what is left
   begins right behind it, though any number of reads bring them. The answer of another server that goes on until the connection's end has a claim of its own. Below these stands one about the reads alone (`EachByteOnce`):
   what came with all of them is what was used of each, one after the other, and then what is left over. So no byte is lost between two reads, none comes twice, and none overtakes another.
2. **WebSocket frames.** A frame that we write is read back as the same frame by a reader that was written down from RFC 6455. A client's frame is never refused if that RFC allows it, and what we take for one, that reader takes for
   the same one. Which frame may follow which isn't in any contract.

They are proved from what the contracts of `BodyReader::part`, `Inbox::show` and `keep`, `parse_request`, `parse_frame` and `server_frame` promise for one call, for any number of calls, and `proofs/Calls.antt` ties them to the contracts that the
compiler sees. Our bodies in chunks are stricter than RFC 9112's in two places: a chunk's size has eight digits at most, zeros in front included, and no blanks may stand before the `;` of an extension.

**What they leave open is the loop that reads from the socket**, in crates/http, which has no contracts. It has five things to do right, each a few lines, and [http/DESIGN.md](../crates/http/DESIGN.md), "What is proved, and what isn't", names
them with their places. It also has to count from the right byte how far it has looked for a head's end in vain (`Connection::scanned`). If it didn't, a client would wait for its answer until its time is up, but no byte would be taken for
another request.

### The store

[store/DESIGN.md](../crates/store/DESIGN.md), "What is proved, and what is tested", has all of it, with what each theorem takes for granted. In short:

- **A crash.** Take a store that was killed or lost its power at any moment, and then again during any number of starts. The next start finds every batch that somebody was told is durable, and all batches before it. It may also find some that
  nobody was told of, but none with a gap before it. Once the store is open, the next crash takes away nothing that the start found (`Opens` in `specs/Opening.antt`).
- **What is written is read back.** What `encode` writes for a batch, `decode` reads as that batch. For what is in the log, a view that is made afterwards answers with what the last batch wrote for a key, or with an error, and never with other
  bytes. That is a theorem about the program's own functions (`ReadsWhatWasWritten` in `specs/Types.antt.later`).
- **Events.** A subscriber who asks again and again, and who has heard of no gap, has every event that is due (`MissesNone` in `specs/Events.antt`).
- **Accounts.** Which accounts there are, their numbers and whom a DID leads to is what the model says, after each part of a batch and at a start, and no DID ever gets two accounts.
- **Damage.** A read gives the bytes that were written, or an error, unless the damage has the same keyed sum. How few secrets let that happen is proved.

What that doesn't say:

- It takes for granted that the disk keeps what it said it had synced, that a rename leaves the old file or the new one, and that the checksum notices a torn group.
- `Opens` is proved of a description of the store. Much of the code is proved to do what the description says, and the rest is tested: the locks, what the housekeeper moves from the log into an account's files, and the parts of a start that no
  contract joins.
- A repository that comes as a whole (`Store::load`) is written into the account's files and not into the log. That its files have what the caller gave, and that the account then has just these and the rows that were written meanwhile, is tested, also with a crash at every step, and in no theorem.
- A store that was put back from a backup goes on in numbers further ahead, and `Opens` doesn't speak of a start after that. It is tested, with a crash at every step, and so is that each copy opens as the store was at that point.
- It doesn't promise that a start succeeds: a full or broken disk can still prevent that.

So "the store is proved to survive a crash" says too much.

## What a planted bug says

We planted bugs into most crates, one at a time, to see who notices: the prover, or the tests under rustc.

**That the prover refuses one says little by itself.** A proof follows the code's own words, so it can lose its shape without anything being wrong. Of 23 changes in mst and repo after which the program does the same (`1 + i` for `i + 1`), antt refused
15 as well, of 51 in json and lexicon 17, and of 27 in http_wire 14. A change of an `if`'s condition is always refused, since the compiler names what is to be shown after its conditions. Even values at which "the goal fails" are no evidence: antt named
some for a harmless change too, and they were for a step of the proof. [WORKING.md](WORKING.md), "What a refusal is worth", has the rule that comes from it: a bug counts as caught only if the contract of its own function is false for values that we have.

| Crate | What was found |
|---|---|
| repo | 20 bugs picked by chance: each makes its function's contract false (`tools/tree-specs/planted/noticed.py`), and the tests notice all 20. Of 12 more it isn't known |
| mst | 20 picked by chance: 19 do, and the tests notice these. The twentieth does no harm by its contract: it makes `diff` read more nodes than it has to. Of 108 more it isn't known |
| json | The tests notice 213 of 217, one of these only by never ending. For the other four the goal is false, so only the proof has them |
| lexicon | The tests notice 74 of 83, and the proof has the other nine. Of 19 in how a schema is read from its document the proofs let 17 through, and the tests notice all 19 |
| http_wire | Each of 112 makes a contract false, and the tests notice all 112, five of them only by the contracts, which run on values with the ordinary tests |
| http | There is no proof to ask. The tests notice all 33 in the five things above (`tools/tree-specs/planted/http.py`), and 60 of 61 in how places are given and taken (`tools/net/planted.py`). Four and seven of these got past them at first, and have tests since |
| space | Of 208 the tests notice 206 (`tools/space/mutants.py`). Nobody can see the other two: one takes an input of 4 TB, and in the other a key on the wrong curve is refused one step later, with the same words |
| store | Of 46 in how a repository comes as a whole (`planted/load.py`) the tests notice all, and of two more nobody can see anything (`planted/load_harmless.py`). Of 47 in the accounts, 46 make a contract false, and the last one, which refuses what is allowed, fails a test. The tests notice 46 as well. The one that they miss gives out a number that is one too low after a checkpoint, which does no harm as long as a checkpoint's own number is above all of its accounts' |
| factor | Each of 29 is refused by the prover (`tools/data/planted/factor.py`) |
| server | Of 41 in imports and the reserved keys the tests notice 40, and nobody can see the last one. Of 86 in repositories that no batch has room for they notice 82. [server/DESIGN.md](../crates/server/DESIGN.md) says what the other four are, and has the rest together with [OAUTH.md](../crates/server/OAUTH.md) |
| backup | Of 105 the crate's tests notice all (`tools/backup/mutants.py`): in what is removed, also when the clock was wrong, in how the lives of a server follow on each other, in the first start after a restore, in what is taken for sent, in which names speak of a newer life, and in what `check-backup` says that is missing. Eight got past them at first, and have tests since. In what decides whether a restore may say that nothing is missing the proof refuses 29 of 29 (`tools/backup/planted.py`). Of 33 more in what a whole server does (`tools/backup/plants.py`), such as a piece of the log that goes out before the files that it names, a group that is left out, an older copy that isn't noticed and numbers that don't jump far enough, the scripts in `tools/backup` notice 29. One of these, `new-names`, shows in about half of the runs. The other four get past them: a restore that doesn't go on inside of a larger piece (`strict-line`) and an object that is shorter than any of ours (`trusts-lengths`), which only the crate's tests notice, a checkpoint that is called good for a moment too early (`early-checkpoint`, in none of 28 rounds), which nothing notices, and a log that goes out without a pause (`never-rests`, in none of 16), which holds up no checkpoint any more |

These bugs are those that came to mind, and a test tries only the cuts and the states that it has. So this isn't a proof either.

## What is tested

**Conformance.** cocoon's harness sends the same requests to the reference and to us, and compares every answer (`conformance/run.sh diff`). **All 102 scenarios of M1 and all 115 of M2 pass**, both with rustc's build and with the
program that Rattle's compiler makes with `--checked`. The harness isn't public yet, so nobody else can repeat this so far ([WORKING.md](WORKING.md), "The comparison with the reference").
What still differs is on purpose: `conformance/allow.yaml` has each difference with its reason. [RESULTS.md](../conformance/RESULTS.md) has the names. M2's scenarios don't
ask for 16 of the methods, so scripts compare those with the reference: `tools/surface/admin.py` and `tools/surface/apps.py`.

**The whole program.** `tools/surface/life.py` goes through one account's life, with the server killed between the scenes: 260 checks. `tools/surface/move.py` moves an account between two servers, with a space: 174 checks. `tools/surface/older.py` runs a program from before there were spaces on data that have some, and the newer one after it: 66 checks. `tools/surface/yubikeys.py` signs in with YubiKeys, with a stand-in for Yubico that also lies and keeps silent, across kills, a restore, and a program from before there were any: 51 checks, with the build that has no checks of its own and no proof. `tools/surface/yubikeys_attacks.py`, `tools/surface/yubikeys_mends.py` and `tools/surface/yubikeys_epochs.py` are somebody who wants to get in without the key, by an older program and by a copy too, and with a file of an account that is gone: 26, 54 and 95 checks, and nobody got in. `tools/surface/yubikeys_walks.py` goes back and forth at random between three programs and copies of the data, and somebody takes what they can get on the way: 20 walks by default, and nobody had anything at the end, but for one case that no program can see and that [DOCKER.md](DOCKER.md) names: a copy that somebody puts back by hand, under a program from before there were YubiKeys. `tools/surface/crawl.py` looks at how the
server asks relays to crawl it: 31 checks. All pass with both builds. `tools/surface/relays.py` goes through eleven scenes with a relay, with a stand-in that does as indigo's relay does, and says how long it stays away. 26 mistakes were planted into that (`tools/oauth/crawls.py`), and a test has noticed each.

**Moving, with the tools that people use:** `tools/moves/run.py` takes accounts from the reference to this server, back, and from one of ours to the other, with goat, with the script of Bluesky's documentation, with the requests of the page Airport, with PDS MOOver's own code in Chromium, and with
the commands of [MOVING.md](MOVING.md) as they stand there. A relay and somebody behind it say what others see of it. 132 moves with 7,303 checks: `did:plc` and `did:web`, a second factor by mail, handles of one's own, accounts that were taken down, kills between any two steps, there and back, without the old server, to a server that no
relay has ever read, with 5,000 pictures, with a video of 300 MB, with spaces, in pieces past a proxy that takes less than the repository, and fetched by the new server, also while the old one is slow, away for a while or gone, says of no file how long it is, or has them at another address. All go well. With a checkout of cocoon there are 105 more, from that server and to it. A million records (333 MB) take goat 12 s from one of ours to the other, and 3.5 million (1.2 GB)
75 s, with 91 and 167 MB of memory in the new server. What the tests found on the way is mended: apps couldn't move an account at all, the 1,001st file of a day was refused, files without a signature lost their type, and an account could stay `deactivated` for others after it had come. No real account
has moved with them, and no server on the internet was in it.

31 of these leave a stand-in for bsky.social, go back to it, or have a code from a mail to sign in with. Bluesky's program for that name isn't public, so the stand-in is made of what is (`tools/moves/entryway.mjs`), and what it can't know [MOVING.md](MOVING.md#from-blueskys-servers) says.

**The reference's own tests** (`tools/reference-tests/run.py`): 583 of the 635 that can be asked of a server pass. The other 52 differ on purpose, and `verdicts.txt` there says why for each.

**Accounts for agents**: `tools/surface/agents.py`, 41 checks, and 54 with a program from before there were any on the same data. The real store and the PLC directory's own server, a kill between the two, and a restore. What each refusal is for, and trouble at each step, is in `tools/surface/tests/src/accounts/agents.rs`.

**DIDs, handles and keys** against the PLC directory's own server, which refuses what the real one would: `tools/surface/dids.py`, 198 checks, with the server moved to another name, given another rotation key and killed 6 times on the way, and all accounts given
other keys with two kills. `tools/surface/goat.py` does what an owner does, with the tool that people have for it: 41 checks. `deploy/check-connected --only again` moves an instance to another name with indigo's relay and an AppView behind it, which show what people write there after what they wrote before.

**OAuth** with clients that others wrote: `tools/oauth/library.py` with the reference's own client library, and `tools/oauth/browser.py` in a real browser. All 35 and 24 checks pass with both builds.

**YubiKeys.** 94 mistakes were planted into what the server does around the proof (`tools/oauth/touches.py`), and a test has noticed each. No real key and no server of Yubico's was in any test.

**Kills.** Nothing that had been called durable was lost:

- the store alone, on real files (`crates/store/tools/tests/src/bin/kill.rs`): 800 writers killed, 253,611 batches, 424 comparisons;
- the whole server (`tools/rig/crash.py`): 60 rounds of writes, each ended by a signal, 96 starts that were killed too, and 49 torn ends put behind the log. 142,821 records, 2,492 exports and 8,912 blobs were read back, and nothing was wrong.

**Backups** (`tools/backup`). `kills.py` ends the server at a random moment under load, restores the backup, and compares all repositories and blobs with what was answered before the moment that the restore names, and with what the server itself had said to be safe. In some rounds the restored server
goes on and the old one has to be refused, or somebody asks for an earlier moment. Nothing was missing or wrong:

- each restore has to come as far as the names in the backup say that one can, which the script reckons in a way of its own;
- to a folder: 100 rounds, then 62 with a consumer that follows the firehose over the restore, and 42 after the last changes; with Rattle's program 25, and 12 to a bucket that fails;
- to MinIO, Garage, SeaweedFS, versitygw and RustFS, 8 rounds each, through our own egress proxy;
- to a bucket that takes up to 1.5 s for each piece of the log, with repositories that are imported in one batch of 28 MB, larger than any piece;
- to a bucket that fails 5 % of the requests, loses 5 %, answers 10 % late and lets 1 % hang, to a slow one, and to a bucket and a folder at once;
- `rot.py` damages and removes one object after the other: 19 checks. `after.py` has accounts that moved away after the restored moment, sessions, spaces, and lives that follow on each other: 60 checks;
- the first start of a restored server, cut off at any moment; and a folder from an old restore, which has to be refused once the old server has gone on;
- `stranger.py`: a bucket of whose answers half are empty, cut, far too long, not HTTP, or have dates, sizes and names that nobody would write. The server has to stay, and to be whole again once the bucket is. `a_bucket_of_a_stranger` in the crate's tests does the same with 60 folders;
- `rare.py`: two servers begin with one place in the same seconds, while the bucket takes 9 s for a claim or doesn't answer. Only one goes on, and what it has can be restored. And a server is killed while it mends one of two gaps in 130 MB of log: the next one mends both, and calls nothing safe before that. And something in front of the bucket says 404 to everything for a while. And an older copy goes on by itself while the bucket is away, is refused after that, and gets other numbers: a restore brings what that server has, and nothing that the old one had written at the same positions;
- `unread.py`: a blob, one of an account's two files or the newest checkpoint can't be read here, from the start on or from some moment on. Everything else gets there as before, everybody is told which thing is lacking, and it follows once it can be read;
- `kept.py`: from one day on the server can't read one account's base, another one's top, a picture, a part of a fourth one's rows, and one post of a fifth. Then nothing of that goes from the backup in five days, though it keeps two, neither by itself nor with `clean-backup`. `refetch` brings all of it back on the first day. Later a restore has everybody else as they were at the end and these off, the
  moment that it names has each of them byte for byte, and they are carried over from there to the server that goes on, with the commands of [BACKUPS.md](BACKUPS.md) as they stand there. Somebody listens to the firehose meanwhile, and doesn't hear that any of them was deleted. The faults that it has to find are a list that doesn't say that it lacks an account, a cleaning that doesn't look, an account whose loss nobody notices, and a deletion that is told. That a file goes over the good one without a look at it only the crate's tests notice;
- `coming.py`: an account brings 84 MB while the backup takes 1 MB in a second, and the machine is lost meanwhile. Of what others have written all is there up to 3 s before the end, and that account is off;
- `many.py`: a bucket with two million small pieces of the log, as a server leaves them that may not delete;
- `clocks.py`: the clock is set back by hours and ahead by days while the server runs, and while the backup is away. The signs of life go on, the line that it is behind comes after five minutes, and a restored server whose clock is behind gives out higher revs than the old one all the same.

- lives of a server by this program and by the one from before 2026-12-24 in turn, in one backup, and restores by either of them: 12 rounds of `kills.py` each;
- with `deploy/`: the machine is gone, and an instance comes back from the copy of its secrets and the bucket, under another name, with a relay, an AppView and the directory's server beside it. And updates that fail or are taken back, with a bucket and a folder at once.
  From a backup without one picture it opens too, and with a hole in the log only if somebody says `--as-they-are` (`deploy/check-connected --only restored`);
- with `docker/`: to a bucket on the internet and to one at home by its address, to a folder at the same time, and back into a new folder, by the commands of [DOCKER.md](DOCKER.md) (`docker/rehearsal/rehearse.py`). The commands of [BACKUPS.md](BACKUPS.md) for a server without `deploy/` were run as they stand there.

**Not tried:** Amazon's own S3, or any other that one pays for. A real bucket with more than some ten thousand objects, as the one with two million is a stand-in. A backup that is weeks old: what is removed then is only tried with made-up histories.

[CRASH.md](../conformance/CRASH.md) says what that doesn't show, such as a power cut, or real sizes. It also has a disk that fails or is full, and updates and the way back (`tools/rig/upgrade.py`).

**With docker compose** ([DOCKER.md](DOCKER.md)): `docker/rehearsal/rehearse.py` goes from an empty folder to a server with people on it, with the real cloudflared and a token, a stand-in for Cloudflare, and the network of `tools/moves` around it. In there are sign-ups with a code, mails by TLS with a password, 80 MB in one request, 133 MB of a repository in pieces and a video of 130 MB that the server
fetches, moves in and out by the page and with PDS MOOver's sign-in, restarts and a kill while people write, an update with its copy of the data and both ways back, restores, one of them from a backup that lacks something, 20 mistakes in the settings, the firewall seen from each program's place, and a kernel without Landlock. Also a backup's disk that isn't there, another address and other keys for all accounts, both by the commands of the page, and
**somebody in the server's place** (`docker/rehearsal/intruder`): a program that asks the egress proxy for as many writes to the directory, mails and uploads to the bucket as it can, while the proxy is started anew and killed in between. `docker/rehearsal/restarts.sh` starts, stops and kills Docker itself. **Not tried:** Cloudflare itself, Unraid itself, an uplink that is slow, a mail provider with limits of its own, and a copy before an update of more than some hundred MB.

**Hostile clients** (`tools/net/attack`): slow ones, half-sent requests, floods and random bytes, and the same conversations with two servers, one built by rustc and one by Rattle (`twins.py`).

**The file with a verdict** has a round of its own, `tools/rattle/try-proved`. [MEMORY-SAFETY.md](MEMORY-SAFETY.md) says how that went, and for which file.

## Known faults and limits

These are about what is here, not about what is missing. [PUBLIC.md](PUBLIC.md) says which of them matter on a public server, and what to do.

**When it's busy**

- **A write is refused at once, with a 503, if more than 40 MiB wait for the disk.** Four importers that sent 25 MB each all the time did that to 1 of some 740 small writes beside them. Nothing is lost, and whoever asks again gets through.
- An account that sends several records of over 16 KB at once gets some 503s from its own writes, though nothing else goes on: 0.04 % with 4 connections, 0.9 % with 8, 4.7 % with 30.
- An account's 32 places at the disk are shared by its sessions. So a stolen session that floods gets the owner some 503s for larger posts, until a new password.
- **Rattle's program keeps more memory than rustc's**, as its allocator has a heap for each thread. After eight storms one after another, made to use as much as visitors can, it had 486 MB at rest, and 1.2 GB at the busiest moment. A start on the
  same data needs 89 MB. What it can take on paper is in [CRASH.md](../conformance/CRASH.md), "How much memory it may take".

**When somebody attacks it**

- **While a large attack on sign-ins lasts, newcomers can't sign in from a new network.** Networks from which somebody has signed in to the account before go first. Beside 600 strangers at a time, each from another address, 52 of 52 sign-ins from known
  networks got in, and 0 of 24 from new ones. Without invite codes somebody with 60 accounts can crowd out known networks too: then 2 of 24 got in. [server/DESIGN.md](../crates/server/DESIGN.md), "The lanes", has what an operator can do.
- **Somebody with an account here and 25 to 29 addresses can use up what OAuth may fetch**, 600 documents in five minutes for all apps. Then sign-ins through apps, and their refreshes, get a 429 until the five minutes are over.
- **Whoever opens some hundred connections a second can keep others waiting** ([http/DESIGN.md](../crates/http/DESIGN.md), "When the places run out").
- **A panic ends the server**, for everybody. No request is known that causes one.

**When something breaks**

- An event in the log that can't be read is looked at five times within some six minutes. Then consumers go on behind it, and are told that something is missing. On a disk where half of all reads fail at random, 9 % of the good events are given up like
  that until the next start.
- **An older copy of the data goes back in the firehose's numbers.** A consumer that comes back with a number that falls inside the new ones can't be noticed, and misses events. `diamondback restore` jumps ahead of all of these, and a server with a backup refuses to start on data that are older than that, if the backup answers within ten seconds, and if they haven't gone on by themselves for more than a day. A copy
  that somebody has made by hand, for a server without a backup, still does it.
- **With two backups a restore may bring back what somebody had gone back behind.** It takes the one that knows more, and looks only at how far each has come. If the server that began at the earlier moment has reached only one of the two, as when it ended within seconds or the other one was away, the other one still has the old
  server's end. That is by reading, and not tried. `restore` says of which moment and which life the state is, so look at that line after going back, or name the moment once more with `--before`.

**On the wire**

- Junk behind a request's body gets a 400, or no answer if the client is seen to have gone first. That is a race, about 80 to 20.
- At a stop, and when connections are short, one that is idle for us but has a request on its way is cut. HTTP/1.1 has no way to say so before.

[http/DESIGN.md](../crates/http/DESIGN.md), "What it doesn't do well", and [OAUTH.md](../crates/server/OAUTH.md), "What stays, and has to be known", have more of this kind.
