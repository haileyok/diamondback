# The server, killed again and again

`tools/rig/crash.py` runs the whole program under load, ends it at a random moment, starts it again on the same folder, and compares what is there with what the
clients were told. It says: nothing that was acknowledged was lost, what was deleted stayed away, and the firehose stayed the same. That holds for what rustc makes and for
what Rattle's own compiler makes, with a fast disk and a slow one. A killed process says nothing about a power cut: what was given to the kernel stays. For
that there is the store's own simulation.

Commits named here are from before this repository's history begins.

## How to run it

```
export RIG=<a build folder> TMPDIR=<a scratch folder>
tools/rig/build.py --real store build                          # 30 to 80 s
tools/rig/crash.py --seed N --rounds 25 --seconds 4            # 5 minutes. Add --sync-ms 20 for a slow disk
tools/rig/crash.py --rounds 25 --seconds 3 --start-kills 0.7 --torn 0.8    # 10 minutes: starts killed in a row, over a log with a torn end
tools/rig/crash/plants.py small short                          # the same server with other options
tools/rig/crash.py --rounds 30 --seconds 3 --keeps-events 60 --binary $RIG/../plants/small --sync-ms 15 --big 0.05
tools/rig/crash/twice.py                                       # 1 minute: the same write twice at once
tools/rig/crash/behind.py                                      # 80 s: readers of the firehose that are too slow
tools/rig/crash/orphans.py                                     # 4 minutes: kills around a new did:plc
```

The exit status is 0 if nothing was wrong, else 1 with lines that begin with `BAD`. A seed gives the same clients and
moments, but not the same run, since threads and disk take their own time. Everything listens on 127.0.0.1, and the PLC directory is one in the script.

`--binary` takes any other build. For a program without a loader, as Rattle's compiler makes it, `--sync-ms` works by strace's fault injection. Run such a program only in a box without a
network and with one folder to write.

`small` has no bug. Its options make the housekeeper do within seconds what takes it hours: it writes the accounts' files and checkpoints, and forgets events after 60 s.

## What a round is

24 clients make up to 40 accounts, sign in, refresh and end sessions, write, change and delete records, send applyWrites and upload blobs. Some requests come twice at
once. Moderators take accounts down and lift that, owners turn theirs off and on, and some delete them with a code from a mail. There are also apps with a password of their own that sign in, upload
and are revoked, owners who choose a new password with a code from a mail, many uploads that nobody writes a record for, up to 120 of them in a row, and blobs that a moderator takes down. With a program that lets apps in by OAuth, as 59cd0e27 does, there are such apps too: people say yes, the apps get their tokens, refresh them, write and
upload, send a used code or an old refresh token once more, and are given back (crash/grants.py). `--no-oauth` leaves them out. Three to four consumers
read the firehose. Then comes a SIGKILL at any time or right after an answer, or a SIGTERM, or both. Some starts are killed too. After the next start:

- Every acknowledged write is there: getRecord, listRecords, getRepo, getBlob, listBlobs, getLatestCommit, listRepos, refreshSession. No deleted record is back, and nothing is there that nobody asked for.
- A request without an answer happened entirely or not at all.
- The firehose from cursor 0 is what it was, byte for byte, then goes on. No seq stands for two events. Each commit follows the last one of its account. Each change has its event. No consumer missed one.
- Each export has the root and the records that the server says. atmos v0.9.3 reads it too, checks the signature, and builds the tree again.
- An account is in the state that was acknowledged last: for getRepoStatus, listRepos, reads, sign-ins and sessions, and in the firehose, in order. Its records are all there while it is off.
- Of a deleted account nothing is there: no answer, no session, no file of a blob, and no event but the one that says that it is deleted. Its handle and address are free again, and who takes
  them gets nothing of it.
- An upload that no record names ends with the password that sent it: with an app password that is revoked, a new password, a takedown of the account or its end. Once the server has swept after its start there is no file
  but those of blobs that a record names or that still wait for one, and all of these are there. checkAccountStatus counts exactly as many blobs. Nobody else's uploads went along.
- A revoked app password lets nobody in, and neither do its sessions and access tokens. The other apps' sessions go on. After a new password none of the old ones does.
- An app that was let in by OAuth goes on with the tokens that it was answered last, and a code that nobody has used is good for its 5 minutes. A used code and a replaced refresh token are not, and end the grant if they
  come again. A grant that was given back, or whose account got a new password or was taken down, lets nobody in, and what it had left waiting is gone.
- A blob that is taken down stays so, whether a record names it, it waits for one, it is gone, or it never came: nobody gets it, and nobody can upload it or name it.
- No DID that has an account was ended in the PLC directory.
- After a SIGTERM the exit status is 0.

## Runs

Each of these ended with "nothing was wrong". The runs before 2e35832 leave out the requests that come twice (`--without twice`), as those found the first bug, and those before seed 503 have no
changes of an account's state. "Older" is cccc54c, which has the store with its housekeeper and neither of the fixes below.

| Seed | Commit | Options | Rounds | SIGKILLs under load | during a start | SIGTERMs | Requests answered with 200 | Events |
|---|---|---|---|---|---|---|---|---|
| 67 | 59cd0e27, **Rattle's compiler**, checked, -O3 | usual, `--torn 0.5 --start-kills 0.5`, apps by OAuth | 14 | 12 | 17 | 2 | 24,468 | 16,066 |
| 68 | 59cd0e27, **Rattle's compiler**, checked, -O3 | usual, `--sync-ms 20`, most kills right after what an app by OAuth was answered | 14 | 11 | 1 | 3 | 18,245 | 13,227 |
| 65 | 59cd0e27 | usual, `--sync-ms 30`, most kills right after what an app by OAuth was answered | 16 | 13 | 2 | 3 | 18,460 | 13,133 |
| 63 | 59cd0e27 | usual, apps by OAuth | 16 | 13 | 3 | 3 | 43,177 | 27,208 |
| 64 | 59cd0e27 | `small`, `--torn` and `--start-kills`, apps by OAuth | 16 | 15 | 8 | 1 | 38,441 | 24,074 |
| 56 | 0fcdbaed, **Rattle's compiler**, checked, -O3 | usual, `--torn 0.6 --start-kills 0.6` | 20 | 16 | 41 | 4 | 69,871 | 47,482 |
| 57 | 0fcdbaed, **Rattle's compiler**, checked, -O3 | usual, `--movers 2 --sync-ms 20` | 20 | 16 | 5 | 4 | 19,480 | 14,701 |
| 51 | 0fcdbaed | `small`, `--torn 0.8 --start-kills 0.7` | 14 | 9 | 36 | 5 | 46,484 | 31,853 |
| 52 | 0fcdbaed | usual, `--torn 0.5 --start-kills 0.5` | 14 | 12 | 11 | 2 | 62,138 | 41,085 |
| 53 | 0fcdbaed | `roomy`, `--torn 0.4 --start-kills 0.4 --movers 2` | 14 | 11 | 3 | 3 | 36,149 | 25,271 |
| 54 | 0fcdbaed | usual, `--sync-ms 30 --movers 2` | 14 | 13 | 1 | 1 | 12,913 | 10,176 |
| 55 | 0fcdbaed | `small`, `--births 10 --start-kills 0.5` | 14 | 12 | 16, and 17 of a first start | 2 | 40,000 | 26,481 |
| 21 | 63517f3 | usual, `--torn 0.3` | 20 | 17 | 0 | 3 | 33,817 | 23,793 |
| 22 | 63517f3 | `small`, `--torn 0.3` | 16 | 16 | 6 | 0 | 28,717 | 19,876 |
| 23 | 63517f3 | usual, `--sync-ms 30`, most kills right after the answer to who revokes an app password | 16 | 16 | 1 | 0 | 9,439 | 7,651 |
| 6 | 61d379b | usual | 5 | 2 | 2 | 3 | 7,293 | 5,044 |
| 5 | 2f4c174, without takedowns of blobs | as 23 | 14 | 13 | 3 | 1 | 8,605 | 6,891 |
| 921 | 46b4387, **Rattle's compiler**, checked, -O3 | usual, `--torn 0.8 --start-kills 0.7` | 25 | 17 | 51, and 35 of a first start | 8 | 44,434 | 36,994 |
| 922 | 46b4387, **Rattle's compiler**, checked, -O3 | the same, `--sync-ms 20` | 25 | 19 | 70 | 6 | 24,939 | 20,963 |
| 911 | 46b4387 | usual, `--torn 0.8 --start-kills 0.7` | 25 | 19 | 58, and 31 of a first start | 6 | 32,578 | 27,170 |
| 912 | 46b4387 | the same, `--sync-ms 20` | 25 | 21 | 51 | 4 | 24,276 | 20,434 |
| 913 | 46b4387 | the same with small limits, `--keeps-events 60 --sync-ms 15 --big 0.05` | 25 | 18 | 62 | 7 | 23,999 | 20,168 |
| 901 | 1af63c2, **Rattle's compiler**, checked, -O3 | usual | 25 | 21 | 2 | 4 | 52,535 | 43,368 |
| 902 | 1af63c2, **Rattle's compiler**, checked, -O3 | usual, `--sync-ms 20` | 25 | 22 | 5 | 3 | 23,430 | 19,831 |
| 803 | 3fffc98 | usual, `--sync-ms 20` | 20 | 14 | 6 | 6 | 23,382 | 19,631 |
| 804 | 3fffc98 | usual | 20 | 11 | 2 | 9 | 62,639 | 51,416 |
| 801 | 9c5acc7 | usual, `--sync-ms 20` | 20 | 18 | 9 | 2 | 21,190 | 17,802 |
| 802 | 9c5acc7 | usual | 15 | 11 | 3 | 4 | 29,763 | 24,546 |
| 701 | eb3abd8 | usual, `--sync-ms 20` | 20 | 18 | 5 | 2 | 19,545 | 16,442 |
| 702 | eb3abd8 | `small`, `--sync-ms 15 --big 0.03` | 25 | 13 | 4 | 12 | 19,695 | 16,570 |
| 602 | 982c2d4, **Rattle's compiler** | usual | 25 | 22 | 3 | 3 | 8,381 | 7,364 |
| 603 | 982c2d4, **Rattle's compiler** | `--sync-ms 20 --accounts 24` | 25 | 21 | 3 | 4 | 9,099 | 7,851 |
| 503 | 2e35832 | usual, `--sync-ms 20` | 25 | 20 | 5 | 5 | 20,083 | 17,073 |
| 504 | 2e35832 | `small`, `--sync-ms 15 --big 0.03` | 30 | 26 | 5 | 4 | 34,747 | 29,140 |
| 401 | 2e35832 | usual, `--sync-ms 20` | 25 | 20 | 1 | 5 | 22,755 | 18,716 |
| 402 | 2e35832 | `small`, `--sync-ms 15 --big 0.05` | 30 | 21 | 6 | 9 | 17,783 | 14,809 |
| 301 | 34384be | usual | 25 | 20 | 4 | 5 | 37,144 | 31,030 |
| 201 | 34384be | `small`, `--sync-ms 15 --big 0.05` | 50 | 38 | 8 | 12 | 30,680 | 26,507 |
| 103 | older | usual | 25 | 21 | 8 | 4 | 57,296 | 47,108 |
| 102 | older | `small`, `--sync-ms 15 --big 0.05` | 40 | 33 | 6 | 7 | 30,339 | 25,845 |

In 503, 504, 701 and 702 together 652 deletions, 641 takedowns, 635 ends of one, 672 deactivations and 471 activations were acknowledged. 73 more had no answer: 20 had happened and 53 hadn't, each
entirely.

orphans.py on 0e468de (seed 5): each of nine moments around a new did:plc is as crates/server/DESIGN.md says, also for a second server on a copy of the data that was made
during a sign-up. Then 60 kills under load, with some errors by the directory, and 20 servers on copies made at any time: the directory took 2,024 DIDs, 1,783 have an account, and none of those got a
tombstone. The other 241 were all ended, the last 9 when an operator named them. Before 0e468de a server on a copy ended the DIDs of accounts, see below.

Also on the older tree: 161 kills during the very first start of a folder (`--births`). All came up afterwards.

Five runs before these ended with errors, and all five were put down to the script: it was wrong about when old events may be gone (three), it didn't know that a slow replay may be told ConsumerTooSlow
(one), and it broke on a refused connection (one). For one of the first three, seed 102, that is likely and not proven: a consumer lacked two events. Seed 201 showed the same with its cause, see below.

### A log that ends in a part of a group, and starts that are killed in a row

A SIGKILL loses nothing that the kernel has, so by itself it hardly ever leaves a torn group. With `--torn` the script makes one after a SIGKILL (crash/torn.py): behind the last whole group it puts a further
one, made of batches that the log has already, with the right position and the right sum, and leaves out a part of it. Nobody was told of that group, so a start has to take the log as if it weren't there, and
nothing of it may stay in the file. With `--start-kills 0.7` most starts are killed too, up to 16 in a row, at any moment of the time that the last ones took. After each of those the end may be torn again,
if the start had come far enough to clean it.

| | 911 | 912 | 913 | 921 | 922 | together |
|---|---|---|---|---|---|---|
| torn ends | 42 | 35 | 20 | 30 | 28 | 155 |
| starts killed before the log's last file was written anew | 30 | 32 | 52 | 29 | 53 | 196 |
| while it was | 5 | 4 | 4 | 6 | 10 | 29 |
| after it had been replaced | 23 | 15 | 6 | 16 | 7 | 67 |

What was there of the torn groups: the head alone 44 times, a part of the first page 37, the first pages 29, all but one page 18, any of the pages 14, and all pages in another order 13. Groups had up to
300 pages. Nothing was lost, nothing came back, every start that wasn't killed came up, and nothing of a torn group was left. Three planted faults show that the script would have seen it, see below.

These are still kills. A power cut can also lose what the start itself had written and not synced yet. The store's own simulation covers that.

## Bugs that it found

- **An answer before its write was on disk.** A deleteRecord, putRecord or deleteSession that found its work done by a request that was still waiting for the disk got its 200 at once. A
  kill then took the work back. `twice.py` on 34384be, with syncs up to 50 ms slower: 10 of 10, 10 of 10 and 8 of 10 were lost. Fixed in 3e92af2: on 2e35832 none of 20 each.
- **Files of blobs that no row names stayed for ever.** Each run left 3 to 33. Fixed in 02d94a5: a start removes them. On 2e35832 none were left. No file that a row names was ever missing.
- **A server on a copy of the data ended the DIDs of accounts** that the first server had made right after the copy. `orphans.py` with 12 kills and 4 copies on eb3abd8: 23 accounts got a
  tombstone. On 0e468de, with 60 kills and 20 copies, none.

Looked for, and not found: a consumer that the end of the log has overtaken and that goes on behind the missing events. `behind.py` saw no such gap on 34384be, which had a weaker check, nor on
2e35832, where nine readers were overtaken and all got ConsumerTooSlow.

## Bugs that were planted, to see whether it finds them

`tools/rig/crash/plants.py` builds these. One run each, on 2e35832 or later, and those of `orphans.py` on 0e468de. crash.py used SIGKILLs only.

| Planted | Found after | It said |
|---|---|---|
| A write is answered when it is submitted, and not when it is on disk | 1st kill | 3 writes lost. In a run on the older tree it took 4 kills |
| Consumers get events that aren't on disk yet | 2nd kill | one seq stands for two events |
| The same since cb5279ff (`early-events`), see below | 1st to 9th kill in four runs, and the 1st in four with `--sync-ms 20` | 1 to 14 events that a consumer had and that are gone, and the next with their seqs |
| A blob's file is written 20 ms after its row | 1st kill | 3 blobs of records are gone |
| A start passes over deletes | 1st kill | 734 deleted records back |
| A start leaves out the last change of a big commit | 1st kill | 130 lost, 50 back |
| A start forgets that an account was deleted | 1st kill | 10 accounts that nobody has, 60 answers of deleted ones |
| A start gives out the events of a deleted account | 1st kill | 592 events that have to be hidden. Since cb5279ff (`unhidden`) 617, also after the 1st kill |
| The files of a deleted account stay | 1st kill | 6 accounts still have files |
| A takedown doesn't end the sessions | 1st kill | 13 sessions that were ended |
| The last 8 KB, or 3 MB, of the log are zeros (`--cut`) | 1st to 2nd kill | seqs used twice, writes and accounts lost |
| A consumer isn't told that events are missing (`behind.py`) | 80 s | 10 of 10 readers had gaps |
| A DID is ended before that is noted on disk (`orphans.py`) | - | found at 2 of the 9 moments |
| DIDs of accounts are taken for ones without (`orphans.py`) | - | found at 3 of the 9 moments. 70 accounts' DIDs were ended |
| A copy of the data is taken for what a crash left (`orphans.py`) | - | found at 4 of the 9 moments. 15 accounts' DIDs were ended |
| What ended passwords have left isn't looked for at a start (`keeps-ended`) | 1st, 1st and 9th kill, and in a fourth run of 10 rounds not at all: it takes a kill between a revocation and what the server does about it | 1 to 7 files are left, and as many rows |
| Of such uploads only the rows go, and not the files (`keeps-their-files`) | 4th kill | 37 files are left |
| Who revokes one app password ends the uploads of all apps (`ends-others`) | 2nd kill | a blob that was uploaded is gone |
| What an app has uploaded goes on counting for it when the owner uploads the same (`keeps-by`) | 4th kill | a blob that was uploaded is gone |
| What an app has left waiting stays when its grant by OAuth is given back (`keeps-guests-files`) | 5th kill | 4 files are left, and 3 rows |
| A refresh token that was replaced is good again (`refreshes-again`) | 1st kill | it was good twice, and the grant went on |
| A grant that is given back is answered and stays (`forgets-the-end`) | 1st kill | getSession and the refresh token go on |
| A grant outlives a new password (`outlives-a-password`) | 1st kill | getSession and the refresh token go on |
| A takedown ends when the blob goes (`forgets-takedowns`) | 2nd kill | 16 times: the blob isn't taken down any more, and can be uploaded and named |
| A start leaves a torn group where it is (`--torn`) | 1st start after one | something of it is still behind the last group |
| A start takes a torn group for damage (`--torn`) | 1st start after one | the server doesn't start |
| Each replay leaves out one event of the last 30 s (`small`, `--late 35`) | 1st late round | 1 event lost |
| A start gives the log's new last file its name before the groups are in it (`--start-kills 0.7`) | 18th killed start | the store says that it is damaged, and doesn't open |

**Since cb5279ff nobody can announce events by mistake that aren't on disk.** `announce` takes a `Synced`, which only a sync makes, or a text that was written from one. So `early-events` is another mistake now: whoever answers a consumer doesn't look at how far the log is
synced, and whoever submits wakes the consumers. If only the first of these is planted, the script needs luck: in 2 of 5 runs of 10 rounds it saw nothing, as consumers are only woken after a sync and the next group is written at once. The store's contract for `answer` rules out both, but only a proof
looks at contracts. Whether a start tells the feed of each deletion is in no type either: `unhidden` leaves them out. With the same seeds nothing was wrong in the program without a fault, nor in `small`.

After a cut of the log the store started as if nothing was wrong. It says so in its DESIGN.md: the file `log/mark` is written at most every 10 s, and a cut behind it looks like a torn end. A
store that refuses to start because of the mark was never seen here.

## Properties that aren't faults

- After a kill, a consumer with cursor 0 can get old events again that the server had stopped giving out before. They are the same bytes with the same seqs. The files still have them, and the
  housekeeper forgets them on its first round. Seen three times, in 175 rounds with `small`: 47, 14 and 9 events, the youngest 60.8 s old. Nobody loses anything.
- An event can go some milliseconds before its time, when one behind it is older. Writes that come at once don't stand in the log by their times.
- After a SIGTERM, requests on idle connections that the server hadn't read yet are cut. None of them ever happened. A proxy in front may answer 502 to them.
- A SIGTERM in the first moments of a start ends the process with the signal's own status, as nobody waits for it yet. 3 of 80 did. The next start was fine.
- When many clients write to one account, some get 503 NotEnoughResources after 8 conflicts. That was 0 to 2 answers in a run. Seed 402 had 150 such answers of another kind, without a line in the log. By
  reading, the store is full there: `small` lets only 4 MB wait for the housekeeper, and 5% of the records are up to 900 KB. The other runs with `small` had 0 to 2.

## What it doesn't show

- A power cut, or another file system. A full disk and a failing one are ends.py's, below.
- Rattle's own build with short options: the housekeeper's files, and events that go. That build is also so much slower that fewer requests are under way at a kill. Seen for one request at a time, in CPU of
  the server against rustc's: a sign-up 23 times (1.06 s, the password's hash), a createRecord 16 times, a getRepo 7 times, an uploadBlob of 1 MB 65 times.
- Handle changes, invite codes and rate limits (both are off), and takedowns of single records. Imports only with `--movers`.
- By OAuth only apps without a secret of their own, each with the scope `transition:generic`. Those that prove who they are, and those that may do less, have their tests in tools/surface/tests/src/oauth, without a kill. No run lasts as long as
  a token or a grant: for a grant's end by time see guests.py, below.
- A PLC directory that is down, a kill while the server looks for orphans again after 5 minutes, and did:web.
- Real sizes: 40 accounts, some hundred records each, at most 1.2 GB of log. No run goes on for days, and only `small` shows what the housekeeper does.
- GETs outside com.atproto.sync may show a write that a crash takes back. crates/server/DESIGN.md says so, and the script doesn't look for it.

## A failing disk, a full one, a SIGTERM and a panic

`tools/rig/ends.py` tries each of these by itself, and then starts the server again and asks for everything that was answered with a 200. All of it was there each time. Under rustc, with
the real store:

| | What clients see | The process |
|---|---|---|
| `sync`: every sync fails from some moment on, four times | 30 writers get no answer | ends with 1 after 6 to 198 ms |
| `full`: no room, 500 MB in all | Uploads get a 503 below `DIAMONDBACK_KEEP_FREE`. Records get one when 38 MB are left. Reads, sign-ins and deleteRecord go on | stays. After a kill it starts with 0 bytes free, also 8 more times in a row. Without the store's `log/spare`, as before 3fffc98, it didn't start until something else gave room |
| `term`: a SIGTERM during 100 uploads and 100 sign-ins | New clients are refused at once. What can be done in 5 s is answered, and the rest is closed without an answer | ends with 0 after 5.1 to 5.7 s |
| `size`: a file that may not grow any more (`ulimit -f`), with the signal for that ignored | An upload gets a 503. A record gets no answer if the log's file ends in the middle of it, and a 503 if it's the next file that can't be made | goes on, but for the log's file in the middle: ends with 1. With the signal as it is, the kernel ends it in all three (SIGXFSZ) |
| `leave`: clients that go within 0.1 s | All places are free again afterwards | stays |
| `blind`: a sandbox that refuses `fstatfs` | Uploads go on until the disk is full | says so once in the log |
| `panic`: a planted one, on an event loop or in a lane | Every client's connection ends, not only that of who sent it | ends with SIGABRT, and answers again 165 to 425 ms after the next start |

No request is known that panics. If there were one, whoever sends it again and again would keep the server down: Docker's `on-failure:5` counts all restarts of a container's life.

### The same with the program of Rattle's compiler

On 1af63c2, both programs from the same sources. A: by Rattle's compiler (stage 5, checked, -O3), in the box of `box.sh`. B: by rustc.

| | A | B, where it was run on the same commit |
|---|---|---|
| `sync`, four times | ends with 1, 11 to 37 ms after the last answer | see above |
| `term` | ends with 0 after 5.11 s. 58 of 100 uploads and 64 of 100 sign-ins got a 200, 36 sign-ins a 503, and 42 uploads were closed without an answer | see above |
| `leave`, `blind` | as above | see above |
| `panic`: `panic!` on an event loop and in a lane, a wrong index, an overflow, an `unwrap` of nothing, and one more after a start | ends with SIGILL after 95 to 324 ms, and 17 to 30 of 90 others get no answer. The next start answers after 105 to 415 ms | SIGABRT after 112 to 163 ms, 16 to 30 of 90, and the next start after 158 to 311 ms |
| `full` | 2 of 4 runs right. The other two lost the server | |

A panic in A unwinds nothing: the process executes an illegal instruction. The kernel closes its connections, as it does after an abort, so clients see no difference. The log names the file and the line in
both, and in A that is the whole path on the machine that built it: 162 such texts are in the file of 403cdc1 (`7c77edfe9da1`), and any that `tools/rattle/compile.py` makes has them. The program of
`tools/rattle/build-proved` has none: its paths are as `crates/server/src/did.rt`, so that is the one to give to others. For a wrong index or an overflow, A writes that from inside Rattle's core and not through the panic hook.

**What `full` found:** the server's log lay on the disk that was full, `eprintln!` panics when it can't write, and that ended the server. It was the same with a log whose reader had gone, and with an unread pipe the
server stood still. Since d268367 everything is written by `say!` (crates/say), which loses the line instead. `ends.py log` tries eight kinds of a broken standard error:

| | A and B before | A and B since d268367 |
|---|---|---|
| a full disk, or a reader that is gone | ends (SIGILL, SIGABRT) | goes on, and the line is lost |
| a pipe that nobody reads | stands still | goes on, and lines are lost |
| closed | A ends (SIGILL) at the first line. With 0, 1 and 2 all closed, A's own log went into the store's file, and the next start refused it. B is right, as rustc's library opens /dev/null | goes on |

`full` was right 10 times of 10 for A and 10 of 10 for B on d268367.

## An update, and the way back

`tools/rig/upgrade.py`: an older program leaves its data, a newer one takes them over, and then the older one gets them back. For each cycle both programs are asked the same on copies of the data, once
before the newer one has written and once after. An answer is one of about 4,000: exports, records, lists, blobs, sessions, sign-ins, states. 3dcc074 has the same crates as 403cdc1. In the rows to 0fcdbae,
63517f3 and 59cd0e2 the clients do all that crash.py's do: app passwords, new passwords, uploads that wait, blobs that are taken down.

| From, to | The newer one is | Limits | Seeds | Cycles that end with a SIGTERM, with a SIGKILL | Answers compared | Events compared | The store had |
|---|---|---|---|---|---|---|---|
| 690c141, ac4be27 | rustc's | small | 2 | 1, 1 | 18,909 | 9,246 | 16 or 25 files of the log, 2 checkpoints, 19 or 21 accounts' files |
| the same | rustc's | usual, `--movers 2` | 1 | 1, 1 | 18,617 | 9,639 | 4 or 5 files of the log |
| the same | rustc's | roomy, `--movers 2` | 1 | 0, 1 | 8,526 | 3,408 | 10, 3, 17 |
| 3dcc074, ac4be27 | rustc's | small | 6 | 1, 1 | 16,668 | 7,413 | 14 or 18, 2, 7 or 11 |
| the same | rustc's | usual, `--movers 2` | 3 | 1, 1 | 17,864 | 10,860 | 3 or 4 files of the log |
| the same | rustc's | roomy, `--movers 2` | 5 | 1, 0 | 9,734 | 4,581 | 9, 2, 15 |
| 0fcdbae, 59cd0e2, with apps by OAuth in the newer one | Rattle's, checked, `47bf499b9acd` | usual | 105 | 1, 1 | 15,066 | 8,192 | 1 file of the log |
| the same | rustc's | usual | 101 | 1, 1 | 16,864 | 9,291 | 1 file of the log |
| the same | rustc's | small | 102 | 1, 1 | 16,093 | 7,834 | 22 files of the log, 2 checkpoints, 5 or 7 accounts' files |
| the same | rustc's | roomy, `--movers 2` | 103, 106 | 2, 2 | 33,935 | 14,915 | 12 to 14, 2, 0 to 19 |
| 0fcdbae, 59cd0e2, `--no-oauth` | rustc's | usual, `--movers 2` | 104 | 1, 1 | 14,759 | 6,570 | 5 files of the log, 1 checkpoint |
| 3dcc074, 0fcdbae | Rattle's, checked, `411817915769` | usual, `--movers 2` | 97 | 1, 1 | 16,281 | 7,742 | 4 files of the log |
| 5ec051d, 0fcdbae | the same | usual, `--movers 2` | 98 | 1, 1 | 17,450 | 9,470 | 4 or 5 files of the log |
| 3dcc074, 0fcdbae | rustc's | usual, `--movers 2` | 91 | 1, 1 | 20,744 | 12,645 | 7 files of the log, 1 or 2 checkpoints |
| the same | rustc's | usual | 92 | 1, 1 | 18,217 | 11,455 | 2 files of the log |
| the same | rustc's | small | 93 | 1, 1 | 16,761 | 7,986 | 11 to 14, 2, 0 or 11 accounts' files |
| the same | rustc's | roomy, `--movers 2` | 94 | 1, 1 | 15,159 | 7,189 | 4 or 5, 2, 4 |
| 5ec051d, 0fcdbae | rustc's | usual, `--movers 2` | 95 | 1, 1 | 17,609 | 10,467 | 4 or 8 files of the log, 1 checkpoint |
| the same | rustc's | roomy, `--movers 2` | 96 | 1, 1 | 18,755 | 7,693 | 7 or 8, 2, 19 or 23 |
| 3dcc074, 63517f3 | rustc's | usual | 61, 71 | 2, 2 | 34,239 | 17,376 | 1 or 2 files of the log |
| the same | rustc's | small | 63, twice | 2, 2, one of them with a BAD that was the script's | 25,020 | 13,449 | 7 to 9 files of the log, 2 checkpoints |
| 5ec051d, 63517f3 | rustc's | usual | 62 | 1, 1 | 16,434 | 9,474 | 1 file of the log |
| the same | rustc's | small | 64 | 1, 1 | 17,827 | 8,508 | 12 or 20, 2, 0 or 11 accounts' files |
| 3dcc074, 5ec051d | rustc's | usual | 1 | 1, 1 | 16,103 | 9,796 | 2 or 3 files of the log |
| the same | rustc's | small | 1 | 1, 1 | 17,615 | 9,162 | 18 or 22, 2, 5 or 13 |
| 2e30475, 5ec051d | Rattle's, proved, `d0e3b324f6e8` | usual | 31 | 1, 1 | 15,913 | 9,499 | 1 file of the log |
| 23bf360, 5ec051d | the same | usual | 32 | 1, 1 | 16,768 | 9,780 | 2 files of the log |
| 403cdc1, 5ec051d | the same | usual | 33 | 1, 1 | 15,899 | 8,638 | 1 or 2 files of the log |
| 23bf360, 5ec051d | Rattle's, checked, `9147a2cd7f6e` | small | 41 | 1, 1 | 16,447 | 8,972 | 12 or 14 files of the log, 2 checkpoints |
| 403cdc1, 5ec051d | the same | small | 42 | 1, 1 | 15,979 | 7,888 | 9 or 18, 2, 0 or 11 accounts' files |
| 2e30475, 5ec051d | rustc's | usual, small | 36 | 2, 2 | 33,655 | 18,941 | small: 15 or 24, 2, 11 |
| 23bf360, 5ec051d | rustc's | usual, small | 35 | 2, 2, one of them with a BAD that was the script's | 34,426 | 22,179 | small: 19, 2, 1 or 16 |
| the same | rustc's | usual | 35 again | 1, 1 | 15,813 | 9,470 | 2 files of the log |
| 403cdc1, 5ec051d | rustc's | usual, small | 34 | 2, 2 | 33,627 | 20,120 | small: 9 or 10, 2, 20 or 21 |
| 2e30475, bc04083 | rustc's | usual | 11 | 1, 1 | 14,489 | 8,033 | 1 file of the log |
| the same | rustc's | small | 11 | 1, 1 | 14,526 | 6,446 | 10 or 11 files of the log, 2 checkpoints |
| the same | Rattle's, `e4dd64d8eecd` | usual | 21 | 1, 1 | 13,855 | 6,435 | 1 file of the log |
| 403cdc1, bc04083 | rustc's | usual | 12 | 1, 1 | 14,292 | 7,599 | 1 file of the log |
| the same | rustc's | small | 12 | 1, 1 | 16,001 | 8,065 | 14 to 17, 2, 9 or 10 accounts' files |
| the same | Rattle's, `e4dd64d8eecd` | usual | 22 | 1, 1 | 11,860 | 6,640 | 1 file of the log |
| 2e30475, 959b804 | rustc's | usual | 1 | 1, 1 | 16,794 | 8,970 | 1 or 2 files of the log |
| the same | rustc's | small | 1 | 1, 1 | 17,085 | 8,439 | 21 to 27 files of the log, 2 checkpoints, 7 to 23 accounts' files |
| 403cdc1, 959b804 | rustc's | usual | 3 | 1, 1 | 17,158 | 11,049 | 2 files of the log |
| the same | rustc's | small | 3, 4 | 2, 2 | 31,915 | 16,036 | 8 to 21, 2, 0 to 9 |
| 23bf360, 959b804 | rustc's | usual | 1 | 1, 1 | 16,818 | 9,850 | 1 or 2 files of the log |
| the same | rustc's | small | 2 | 1, 1 | 16,116 | 6,857 | 12 to 15, 2, 7 to 25 |
| 403cdc1, 2e30475 | rustc's | usual | 1 | 1, 1 | 19,039 | 13,027 | 2 files of the log |
| the same | rustc's | small | 1 | 1, 1 | 16,908 | 8,498 | 20 to 22 files of the log, 2 checkpoints, 0 to 9 accounts' files |
| 23bf360, 403cdc1 | rustc's | usual | 1 | 1, 1 | 17,171 | 11,827 | 2 files of the log |
| the same | rustc's | small | 1, 2 (twice), 3 | 4, 4 | 68,351 | 34,317 | 4 to 32 files of the log, 2 checkpoints, 1 to 44 accounts' files |
| the same | Rattle's, `7c77edfe9da1` | usual | 1 | 1, 1 | 14,816 | 8,061 | 2 files of the log |
| the same | Rattle's, `08be4f68b607` | small | 1, 2 | 2, 2 | 32,154 | 14,081 | 13 to 27, 2, 1 to 15 |
| 23bf360, 222eaea | rustc's | small | 1, 2, 3, 4 | 4, 4 | 69,411 | 35,541 | 13 to 31, 2, 0 to 17 |
| the same | rustc's | small, with 30 or 35 s of rest | 51, 52 | 2, 2 | 32,796 | 7,055 | 3 to 11, 2, 17 to 40 |
| 03a840d, 37a6836 | rustc's | usual | 1 (three times), 2 | 4, 4 | 65,230 | 38,289 | 1 or 2 files of the log |
| the same | rustc's | small | 1, 2, 3, 4 | 4, 3 | 53,246 | 19,875 | 5 to 21, 2, 0 to 31 |
| 690c141, df7122b, with `--movers 2` | rustc's | usual | 1 | 1, 1 | 18,328 | 12,553 | 9 files of the log, 2 or no accounts' files |
| 5ec051d, df7122b, with `--movers 2` | rustc's | usual | 1 | 1, 1 | 15,534 | 8,455 | 7 or 8 files of the log |
| 690c141, 2f38241, with `--movers 2` | rustc's | roomy | 1 | 1, 1 | 17,268 | 4,476 | 7 or 12, 2 checkpoints, 14 or 10 accounts' files |
| 5ec051d, 2f38241, with `--movers 2` | rustc's | roomy | 1 | 1, 1 | 15,118 | 5,045 | 3 or 5, 2, 22 or 15 |

The older program was always rustc's. "small" is with `--keeps-events 60`. "roomy" is too, and is `small` with room for an import's batch (`programs.sh`). Nothing was wrong in any of these, but for the one that says so.
In the two cycles with 0 the older program had refused requests before the newer one ran at all: with the log of `roomy` and imports beside other work "the store took no more", and the script calls that BAD. So these say nothing.
Where events are kept for 60 s, some may go while the script reads them. The server ends such a stream, and the script comes back with its cursor.

Everything was the same, byte for byte, but for 10 exports that had the same blocks in another order, and what follows here. That is so in all programs: from the log the nodes of the tree come level by level, and
from an account's file in preorder. The newer one went on with the data, was killed, and went on again, and so did the older one with what the newer one had written.

- **What is lost:** a code that 03a840d or 23bf360 mailed isn't good in the newer one, nor the other way round. Another one can be had at once.
  Between 403cdc1 and 2e30475 the codes stay good, both ways.
- **Some have to refresh their session** after the update from 23bf360 to 403cdc1. Its access tokens don't say how many times the account's sessions had ended, and 403cdc1 takes that for "never". So whoever had been taken
  down by a moderator at some time, and has signed in again since, gets 400 ExpiredToken for what only the owner may do, until the next refreshSession. That gives a token that is taken. An app does that by itself.
- **Each app that signed in with an app password has to refresh its session once** after the update from 3dcc074 or 5ec051d to 63517f3 or 0fcdbae: 204 of 204 of them to 63517f3, and 284 of 284 to 0fcdbae, by refreshSession, and nobody had to sign in again. Their access
  tokens didn't say which app password they were of, and now one that is revoked ends its tokens too. Sessions with the account's own password go on, 0 of 230 and 0 of 367 had to refresh, and on the way back nobody has to.
- **After a way back an upload may stay for its 6 hours** though its password has ended. The older program knows nothing of whom an upload counts for, and drops that where it writes. Such uploads count for the account, but for none of its passwords.
- **If the older program lifts a takedown of a blob that is gone,** the server says that the blob is here and has no file, until somebody uploads it again. The script did that 8 times: the newer one took each upload,
  and gave the blob out.
- **2f4c174 can't go back** to one of these: they can't read what it writes about an account's uploads. This script found that, and 61d379b mends it.
- **Data that the older one can't read** haven't come up between any other two of these. With a planted server that begins the log's files with another number, 37a6836 refuses the data, changes nothing but `log/next`, and
  the other one goes on with them as before. What it says is "the store is damaged: the header of log/... is damaged", which doesn't tell anybody that the data are from another version.

- **Accounts whose import the newer one hasn't ended** are whole ones to the older one, and it lets them be activated without a word. `halves.py` kills the newer one in the middle of eight imports, has the older one treat each in another way, and goes on with the newer one:
  nothing was wrong from 690c141 and from 5ec051d to df7122b and 2f38241, four and five runs. crates/server/DESIGN.md ("An older program") says what becomes of them. It says so to ac4be27 too, from 690c141 and from 3dcc074, where each account also has uploads that wait: from 690c141 to 63e4faa0, which wrote rows about them that the older one can't read, it finds 19 mistakes.
  With `--movers 2` two more accounts import again and again while either program runs. upgrade.py says how many of those imports a kill cut in two: 5 in the 6 cycles to ac4be27 that count.
  From 3dcc074 and from 5ec051d to 0fcdbae nothing was wrong either, one run each.
  crash.py counts it: with `--movers 3` 50 in the 60 rounds of the seeds 11 to 13, and 63 tries to activate such an account were refused.

- **Who has signed in from a network before** still goes before strangers after the update and after the way back, though 3dcc074 and 5ec051d don't read the rows that say so. `known.py` has 480 strangers try passwords at once and counts who still
  gets in: known ones 48 of 48 in each of three runs (usual and small, two of them with a SIGKILL), strangers 2, 0 and 0 of 48. A control with 0fcdbae in both places: 84 of 84, and 0 of 12.
- **Apps that were let in by OAuth** go on after an older program ran without them. `guests.py` lets two apps in for each of eight cases, on 59cd0e27, kills it, and runs 0fcdbae, 3dcc074 or 5ec051d on the data. Such an app gets 401 there at the methods
  and 404 for its refresh token, as OAuth is off (0fcdbae with OAuth on gives it new tokens, and still 401 at the methods). Back in 59cd0e27, it goes on with its tokens, or with a code that it hadn't used yet, and what it had left waiting is there. If the
  account got a new password, was taken down or was deleted in the older one, the app is out, and what it had left waiting is gone. Then the clock is moved: an hour before the two weeks of a grant are over it goes on,
  and 10 minutes after them it's out in the same way, also when the older one was the first to run then. Nothing was wrong in five runs, nor in two with 59cd0e27 in both places. Planted: `outlives-a-password` is noticed, and `keeps-guests-files` only where it
  runs in both places, as otherwise the older one clears up what it leaves.

- **Invite codes** that are for accounts to give to others have a row more since 93d9a18, and each account notes the code that it came with. `invites.py` has two programs make such codes in turns and people sign up with them, and asks the newer one for each
  code. Nothing was wrong between 93d9a18 and 0fcdbae (usual and small) or 3dcc074: codes of the older one are missing where an account's own are listed, as they have no such row, and are turned off with the others all the same.

**A consumer that begins with the oldest event may be told ConsumerTooSlow, however quick it is.** If its cursor is too old, it begins with the first event that is within the limit. If the store forgets the next ones before
they are read, the server ends the stream with ConsumerTooSlow, and the consumer has to begin again. It takes hundreds of events a second at the limit, or a consumer that waits just there. Since 6445e745 the store keeps events for
25 hours and a consumer gets those of the last 24, so it has an hour for what is about to go. With events that pass their 60 s during the comparison it's common: upgrade.py then begins again, and says how often it had to. 44 of 109
comparisons did, 109 times in all, and nothing was wrong in any. And the store doesn't forget too early: with one replay after another and events that are kept for 60 s, the youngest that had gone was never younger than 60.00 s, 1,029
times in three programs.

**When events are missing after a start.** With small limits events go after 60 s. If more than that lies between two replays, what consumers have seen in between is gone rightly. So the check goes by each event's own
time: one may be missing only if it was older than 59 s when the replay began and if nothing before it is there. `--late S` lets the data rest for S seconds, so that this comes up.
`drops-young`, a planted server that leaves out one event of the last 30 s in each replay, is noticed with and without such a wait.

Planted faults of an update: one that doesn't open the data is noticed at the first start, one that leaves out the last record of each list in 103 and 105 answers, and one after which those with ended sessions
have to sign in again (`signs-out`) in 33 answers of refreshSession.

**How many have to refresh their session:** on a copy, each account's session is tried with a method for everybody and with one for the owner.

| From, to | Have to refresh, of all in each cycle | For what |
|---|---|---|
| 23bf360, 403cdc1 | 15 of 28, 12 of 20 | what only the owner may do |
| 23bf360, 959b804 | 10 of 23, 8 of 20, 8 of 19, 5 of 23 | every method |
| 403cdc1, 2e30475 | 0 of 13, 23, 27, 17 | - |
| 23bf360, 5ec051d | 16 of 29, 11 of 21, 9 of 24, 11 of 20, 20 of 27, 8 of 17, 10 of 25, 6 of 15, 11 of 23, 8 of 16 | every method |
| 2e30475, 5ec051d | 0 of 26, 20, 24, 23, 24, 21 | - |
| 403cdc1, 5ec051d | 0 of 23, 20, 20, 17, 25, 16, 26, 21 | - |
| 2e30475, 959b804 | 0 of 32, 18, 22, 23 | - |
| 403cdc1, 959b804 | 0 of 26, 21, 23, 22, 25, 18 | - |
| 2e30475, bc04083 | 0 of 25, 24, 22, 17, 25, 20 | - |
| 403cdc1, bc04083 | 0 of 22, 18, 24, 22, 21, 13 | - |
| each of these, on the way back | 0 | - |

It's always just those whose sessions had ended before, and crash.py takes accounts down all the time. refreshSession helped each of them, so nobody has to sign in again. 959b804 has the rule that no method takes a token of an earlier
epoch. Its getSession differs from the earlier ones' in two ways, and the script takes only these two: 400 ExpiredToken instead of an answer for the token of an ended session, and 401 AccountTakedown instead of 400
InvalidRequest for an account that is taken down (docs/SURFACE.md says why). A planted server with the same rule (`strict`) had shown the same before.

The script holds its port between two lives, and ends with VOID if another process listens there: a port that was free when the script chose it can be somebody else's when the server starts.

Some cycles ended with an error of the script, which it doesn't make any more: it took a leading `#info` frame for an event, another order of blocks for another export, a sign-up that got a 500 as the server
was being stopped for a name that stays taken, and a token that has to be refreshed for a session that is lost. And if a kill cuts off the answer to a takedown, the clients take that account for active, and both programs
say rightly that it is taken down. The script knows such accounts as `unsure`, and leaves them out of both comparisons.

## An hour of load: does anything grow?

`tools/rig/soak.py --minutes 60` on 1af63c2, three programs side by side on a machine with much else to do. 24 clients write, six read, six break off in the middle, and eight consumers read the firehose:
about 270 requests a second, two thirds of them writes. "A small" is A with the options of `small`: events go after 60 s, and the store's files are small.

| | A | A small | B |
|---|---|---|---|
| Answers, commits | 975,510, 613,977 | 973,753, 612,829 | 953,347, 600,510 |
| Processor time | 1,125 s | 1,107 s | 1,331 s |
| Memory at the start, before any request | 71 MB | 11 MB | 8 MB |
| at rest after 5 minutes of load | 247 MB | 125 MB | 239 MB |
| under load, minutes 10, 20, 30, 40, 50, 60 (its own pages) | 275, 306, 327, 369, 391, 385 MB | 128, 144, 151, 154, 158, 164 MB | 292, 309, 325, 347, 356, 364 MB |
| at rest after the hour | 389 MB | 168 MB | 369 MB |
| after a start on the same data | 175 MB, in 0.52 s | 13 MB, in 0.07 s | 49 MB, in 0.47 s |
| Threads | 21, always | 21, always | 21, always |
| Open files, after 5 minutes and after the hour, at rest | 16, 120 | 19, 17 | 16, 118 |
| Connections, at rest | 0 | 0 | 0 |

Nothing was wrong in any of them: all sessions, records, exports and blobs that were looked at were there afterwards.

- **Open files** grow only with the store's log. It keeps each of its 64 MB files open and removes them after days: 114 of A's 120 were those. soak.py allows for that.
- **Memory** grows, and more slowly with time. What grows is what the store keeps in memory until it writes an account's file, with a limit of 256 MB (`tail_bytes`), and most of the rest is room that the
  allocator has free. That was counted with a library that is loaded before the server and looks at every allocation, d268367 under rustc, 30 minutes of the same load: at rest, 53 MB were in use after
  6 minutes and 71 MB after 243,000 more commits, about 78 bytes for each. The process had 224 and 308 MB, and 163 to 237 MB of that were free inside the allocator.
  With small limits (46b4387 under rustc, 27 minutes, 242,000 commits) the lowest that was in use in any three minutes stayed at 7 to 9 MB from the ninth minute on, and the process went from 152 to
  180 MB at rest. So nothing piles up there. This wasn't counted in a program of Rattle's compiler, which has another allocator.

### 403cdc1, both builds one after the other, and the proved program of 5ec051d

The same load, with usual limits. A: by Rattle's compiler (`7c77edfe9da1`, in the box). B: by rustc (`63f84b85b07f`). C: 5ec051d by Rattle's compiler as `tools/rattle/build-proved` makes it (`d0e3b324f6e8`, in the box).
They ran one after the other, and other tests ran beside A and C for part of the time.

| | A | B | C |
|---|---|---|---|
| Answers, commits | 983,845, 618,230 | 938,197, 590,182 | 1,007,647, 636,385 |
| Answers a second, by sixths | 261, 270, 257, 270, 282, 278 | 250, 258, 249, 262, 265, 261 | 262, 284, 278, 281, 271, 282 |
| Processor time for an answer, by sixths | 1.05, 1.10, 1.01, 1.05, 1.09, 1.09 ms | 1.26, 1.31, 1.47, 1.39, 1.37, 1.39 ms | 1.06, 1.06, 1.04, 1.14, 1.12, 1.06 ms |
| The machine's load, by sixths | 225, 165, 168, 120, 67, 78 | 55, 89, 122, 83, 93, 89 | 73, 67, 81, 96, 322, 76 |
| Memory at the start, before any request | 8 MB | 9 MB | 7 MB |
| at rest after 5 minutes of load | 185 MB | 219 MB | 178 MB |
| under load, minutes 10, 20, 30, 40, 50, 60 (its own pages) | 208, 257, 274, 308, 324, 325 MB | 278, 301, 319, 327, 347, 350 MB | 238, 270, 281, 324, 334, 330 MB |
| at rest after the hour | 331 MB | 356 MB | 333 MB |
| after a start on the same data | 108 MB, in 0.38 s | 53 MB, in 0.62 s | 112 MB, in 0.33 s |
| Threads | 23, always | 23, always | 25, always |
| Open files, after 5 minutes and after the hour, at rest; without the log's | 16, 120; 6, 6 | 15, 115; 6, 6 | 16, 123; 6, 6 |

Nothing was wrong in any of them. What a client waited, in ms, in the first, third and last sixth of the hour: the middle one, the one that 1 of 100 is above, and the longest.

| | A | B | C |
|---|---|---|---|
| createRecord | 1.9, 82, 472; 3.6, 139, 531; 1.4, 94, 360 | 1.7, 176, 1585; 5.6, 151, 660; 3.4, 122, 1159 | 1.7, 64, 357; 1.9, 91, 432; 1.7, 85, 660 |
| uploadBlob | 6.0, 168, 740; 9.6, 324, 962; 5.1, 179, 557 | 5.4, 455, 1583; 12.5, 305, 932; 8.9, 198, 1210 | 5.4, 102, 630; 5.5, 181, 549; 5.4, 217, 1212 |
| sync.getRepo | 2.9, 79, 471; 6.1, 182, 456; 3.1, 114, 250 | 3.3, 243, 712; 10.5, 258, 674; 6.6, 200, 1263 | 2.8, 73, 230; 3.3, 110, 440; 3.1, 86, 473 |
| sync.getRecord | 0.8, 105, 417; 2.0, 166, 362; 0.6, 105, 245 | 0.7, 242, 657; 3.5, 165, 421; 1.8, 137, 789 | 0.7, 66, 232; 0.8, 99, 320; 0.7, 101, 617 |
| sync.getLatestCommit | 0.8, 72, 385; 1.5, 130, 450; 0.5, 103, 318 | 0.6, 273, 689; 3.4, 165, 645; 1.6, 121, 555 | 0.6, 60, 224; 0.7, 88, 381; 0.6, 89, 663 |
| repo.describeRepo | 0.7, 33, 220; 1.1, 87, 559; 0.5, 40, 120 | 0.6, 40, 201; 2.8, 104, 326; 1.9, 105, 369 | 0.7, 35, 188; 0.7, 37, 184; 0.7, 36, 99 |
| createSession, which takes 350 on purpose | 351, 371, 583; 352, 442, 690; 351, 387, 489 | 351, 426, 1819; 354, 464, 926; 353, 472, 1497 | 351, 379, 507; 351, 384, 662; 351, 379, 585 |
| _health | 0.3, 14, 63; 0.4, 67, 169; 0.2, 28, 94 | 0.2, 22, 1584; 1.3, 72, 258; 0.7, 76, 528 | 0.3, 20, 122; 0.3, 28, 180; 0.3, 22, 110 |
| a server that does nothing, beside it | 0.5, 10, 84; 0.7, 43, 114; 0.3, 16, 41 | 0.3, 11, 69; 1.1, 48, 281; 0.7, 40, 323 | 0.5, 16, 42; 0.4, 13, 77; 0.5, 11, 65 |
| the longest of all | 1,895 (uploadBlob, fifth sixth) | 1,819 (createSession, first) | 1,564 (uploadBlob, fifth) |

- **None gets slower** with time: the waits follow the machine's load, which the server that does nothing shows as well.
- **com.atproto.sync's methods wait like writes**, though they only read. Their answer waits until all that it can tell of is on disk (crates/server/DESIGN.md), or a relay could see a commit that a crash then takes back.
- **C's memory** follows the same curve as A's: 341 MB of its own at most, and none more in the last ten minutes.
  Its two threads more are the lane `count` (turn.rt), for checkAccountStatus and listMissingBlobs, which 403cdc1 doesn't have.

### 0fcdbae by rustc, with the new load

Usual limits, OAuth off. New in the load: app passwords, new passwords, uploads that wait, and blobs that are taken down. Upgrades and crash.py ran beside it, up to six at once.

| | |
|---|---|
| Answers a second, by sixths | 252, 275, 273, 256, 267, 265 |
| Processor time for an answer, by sixths | 1.13, 1.18, 1.26, 1.38, 1.40, 1.49 ms |
| The machine's load, by sixths | 79, 134, 35, 198, 96, 406 |
| At the start; at rest after 5 minutes; at rest after the hour; after a start on the same data | 10, 270, 413, 74 MB |
| under load, minutes 15, 26, 36, 47, 57 (its own pages) | 335, 357, 380, 399, 424 MB |
| Threads | 33, always |
| Open files under load, by thirds: all, and the log's | 30, 61, 91; 24, 55, 85 |

Nothing was wrong. The machine stood still 9 times, for up to 5.1 s, and within two minutes of that nothing was wrong either.

- **Memory** grows on as in the hours before, by about 23 MB in ten minutes at the end, which is more than theirs. How much of that is in use and how much glibc holds free wasn't counted here.
- **The processor time for an answer** grew by a third, and that isn't the server: see the next part.

### What the time for an answer says, and what it doesn't

The number to look at is soak.py's "ms of CPU for an answer". It went from 1.13 to 1.49 ms in the hour above. Four more runs of 50 minutes and more, three of them with tools/perf's sampler in the server, say what it was. ms by sixths of the time:

| | by sixths | the machine's load, by sixths |
|---|---|---|
| 0fcdbae, the hour's load | 1.28, 1.36, 1.33, 1.40, 1.44, 1.37 | 96, 101, 118, 67, 151, 75 |
| 3dcc074, the same | 1.85, 1.97, 2.01, 1.80, 1.89, 2.06 | 62, 79, 135, 59, 356, 143 |
| 0fcdbae, `--no-replays` | 1.03, 1.04, 1.02, 0.95, 1.06, 1.05 | 62, 90, 127, 59, 358, 143 |
| 59cd0e2, with OAuth and the two settings for glibc below | 1.84, 1.76, 1.89, 1.92, 1.86, 1.84 | 92, 139, 64, 116, 88, 238 |

- **Consumers that begin with the oldest event** make the load itself dearer: the script starts nearly one a second, and with each minute there is more for them to pass over. In the first run they took 198 µs of each answer in the first ten minutes and 260 in the last ten, and
  44 of those 62 went to passing over events of deleted accounts (`Feed::after`). In 3dcc074 that part grew as well, 10 to 32 µs until minute 34. Without them the time stayed as it was.
- **The machine.** The same password hashes took 419 µs of each answer in the first ten minutes and 458 in the last ten. Nothing about them had changed but how busy the processor's other half was. So a difference of 10% between two parts of an hour, or two runs, says nothing by itself.
- **The mix of requests** stayed the same: each kind came as often in each sixth, by a few percent.
- **A restart on the same data** doesn't change it: 1.00 and 1.08 ms in the eight minutes after one without replays, 1.81 and 2.26 for 3dcc074 with them (the last minute of that alone had a third more than the others).
- **Between two programs** the number compares only with the same load at the same time. In the first minutes of both runs 3dcc074 needed 1.78 ms where 0fcdbae needed 1.18, and nearly all of that was scrypt for app passwords (1.01 against 0.43). The settings for glibc cost about a quarter more, as the part on the allocators below says, and
  the last row has OAuth's proofs besides.

So before it alarms anybody: run the older program beside it, look at the machine's load, and take `--no-replays`. What is left then is the server's.

**The hour with OAuth** (59cd0e27 by rustc): nothing was wrong. 44,718 requests to apps by OAuth, 8,000 times an app asked to be let in, 1,148 replaced refresh tokens came again and ended their grants. The process had 79 MB at rest after 5 minutes, 171 MB after the hour and 75 MB after a start on the same data,
where 0fcdbae without the settings for glibc had 270, 413 and 74.

### What the allocators keep

403cdc1, 25 minutes of the same load, four at once. Under rustc a library that is loaded before the server asked glibc every 30 seconds what it has in use and what it holds free. For Rattle's compiler a
planted server (`gives-back`) called `std::alloc::release_kept()` as often and said what it had before and after. MB; six numbers are minutes 4, 8, 12, 16, 20 and 24.

| | Its own pages | At rest at the end | In use | Free in the heaps |
|---|---|---|---|---|
| rustc, as it is | 204, 253, 262, 268, 272, 274 | 283 | 63 to 95 | 121 to 206 |
| rustc, with `malloc_trim` every 30 s, after that | 138, 154, 164, 169, 173, 182 | 189 | 54 to 75 | 148 to 201 |
| rustc, with `MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=262144` | 61, 68, 83, 81, 100, 102 | 89 | 58 to 89 | 1 to 12 |
| Rattle's, with `release_kept()` every 30 s, before and after that | 143 to 238; 92 to 195 | 180 | - | 30 to 60 given back each time |

- **Under rustc** most of what grows is room that glibc holds free. What is in use is the store's part, which has a limit. The two settings take the process down to that. They cost about a quarter more processor time for
  each answer (1.42 to 1.78 ms against 1.10 to 1.37). They weren't tried one by one. deploy/ gets them for rustc's build.
- **In Rattle's program** what `release_kept()` gives back was far below its limit of 400 MB. The rest is room inside the heap's segments that nothing counts: no limit that anybody can name, about 90 MB more than what is in
  use, growing ever more slowly. In the hour above it was 4 MB in the last ten minutes.

## How much memory it may take

For these settings: two event loops, 40 connections for each client, an invite for each account, no OAuth, no AppView, and a container with 4 GB and no swap. MB of the program's own
pages. "Measured" is `tools/rig/rows.py` on 403cdc1, under rustc (`63f84b85b07f`) and as Rattle's compiler makes it (`7c77edfe9da1`); the others are reckoned from the limits in the code.

| What | At most | Who can fill it | Its limit |
|---|---|---|---|
| Requests that come in or are being handled, and answers that wait | 1,152 | anybody | http's `memory`: 512 for each loop, and an eighth more until every request gets a 503. deploy/check-server measured 1,205 |
| Sign-ins that wait for a password's hash | measured: 916, 734 | anybody, from 17 addresses with 10 MB of bodies, or 48 KB if they are packed | places for 68, 4 for each client. **Nothing counted what a parsed body takes** before 71ae080, see below: 150 KB of nested arrays become 10 to 13 MB, and http counts the 150 KB. With zeros: 512. Packed with gzip, 700 bytes for each of them do the same: 907 to 1,132, 813 |
| scrypt itself | 64 | anybody | four threads. It is in the row above |
| DID documents | 32 | anybody | two halves of 16 (did.rt) |
| Windows of the rate limits | 13 | anybody | 200,000 of them (limits.rt) |
| Requests that wait for an app's document | measured: 561 to 712, 502 to 507 | anybody, but only with `DIAMONDBACK_OAUTH` | places for 256, 16 for each client, 16,384 items in a body |
| What the store hasn't written into accounts' files | 435, or 870 if it can't keep up | accounts | `tail_bytes`, 256 MB as it counts, twice that until it refuses writes, times 1.7 in the process |
| The store's queues | 88 | accounts | batches 40, events 32, rows 16 |
| importRepo | 366 | accounts | one at a time, and eight wait with 256 together |
| Records that take much memory once they are parsed | measured: 575, 451 with 16 accounts that send 40 each at once; 162, 195 with one | accounts | **none of their own.** Eight threads were quick enough. On paper 1,024 may wait, with up to 38 each |
| Uploads that are packed | measured: 561, 416 with 16 accounts that send 40 each at once, 5 MB from 5 KB | accounts | eight threads unpack, and 640 at once that all succeed take 49. **But one that fails once its file is written keeps its unpacked body until that file is gone**, and nothing counts that |
| What the allocator keeps | Rattle's: 928, and room inside its segments that nobody counts. glibc's: no limit is known, 206 seen in 25 minutes, and 12 with the two settings above | - | 400 of freed large blocks, twice that if they were made smaller, and 128 of empty segments (library/heap) |

With spaces on there are these too. Measured with Rattle's program, `--checked` and 3 GB, and one request at a time unless it says otherwise.

| What | At most | Who can fill it | Its limit |
|---|---|---|---|
| importRepo into a space | measured: 484 for a million records in 264 MB, 548 for 1.3 million references to blobs in 98 MB. Without rate limits 876 for three million in 228 MB | accounts | in the one lane that all imports have. The whole file is weighed first, and more than 600 MB of rows is a 413, 100 MB for an account that is active. Before each part of 8 MB the import waits for the store |
| importSpaceMeta | measured: 11 for 11 MB that a wrong file has, 6 for the largest right one with DIDs of did:plc | accounts | 12 MB of file, in the same lane. No part of it is held as it came |
| exportSpaceMeta of the largest space | measured: 270 for 8 at once | accounts | 20,000 members and 50,000 writers, and DIDs of 300 bytes. Eight threads |
| A change of the policy that publishes 20,000 members | measured: 360 for 8 at once, when a DID could have 900 bytes. Reckoned with 300: 150 | accounts | one batch each, and eight threads |
| Writes that replace or delete large records | reckoned: 32 for eight threads | accounts | one old record is in memory at a time, and what they name. Over 32 MB of old records, or of rows, a request is a 413 |
| Updates that wait for syncers | reckoned: 9 | accounts, with syncers that are slow | 10,000 of up to 812 bytes. The update itself is there once for all syncers of a space |
| Messages under way | reckoned: 5 | accounts | 64, with answers of 64 KB |
| Tokens that count once | reckoned: 9 | strangers | crates/server/OAUTH.md, "Spaces" |
| Refusals that wait for their four seconds | in the first row above | strangers | only the answer waits, and the connection counts |

- **Strangers alone** can fill 2.2 GB, and 3.1 GB with all that Rattle's heap may keep. All of their rows at once: 1,648 and 1,379 measured, 2,078 with OAuth on (Rattle's). It fits into 4 GB.
- **Strangers and accounts together** can fill 4.0 to 4.4 GB, and 5.3 GB with what the heap may keep. That doesn't fit. So
  deploy/settings.example has 6 GB.
- **Parsed bodies** have a limit since 71ae080: 4,096 values in the bodies of methods that take a few fields, and a job keeps nothing parsed while it waits. `rows.py` under rustc on 5ec051d and then on 71ae080:
  sign-ins 951 and 19, packed ones 1,214 and 10, the worst within 4,000 values 171 and 90, packed uploads 505 and 203, large records of 16 accounts 530 and 549. And one account whose 60 writes each wait for the disk, while
  another keeps its threads busy: 2,058 and 621. That was the case where no limit held, and it needed more points than an account has in an hour.
- Not in these numbers: the kernel's buffers, which the container's limit counts too. deploy/check-server's `sandbox` measured 1,320 MB with them, for the first row. rows.py ran without a limit of 4 GB.
