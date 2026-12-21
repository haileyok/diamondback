# CPU time per request

Measured on 2026-12-18 with `tools/perf`, at e251407, on one core of an x86-64 server. The goal is at least 4 times less CPU than the reference PDS. The server has grown since, and hasn't been measured again.

Commits named here are from before this repository's history begins.

**What stands under "cocoon" is a development version that isn't published**, so nobody else can repeat its columns so far, nor run `tools/perf`, which also needs cocoon's conformance harness.

**What stands under "Rattle" is Rattle's own compiler** (stage 5 of the bootstrap, `-O3`), the one that a release would come from. No part of the program was proved.

## The result

In short: a write costs 42 to 121 times less than at the reference (10 times with 100 consumers, 27 if 16 clients write at once), an event that a relay catches up on 24 to 44 times less, reads 19 to 48 times, a refresh 8 to 10. An export of an account that wrote everything within
the last day costs only 6 to 8 times less. **Two kinds miss the goal**: `createSession` (2.0), which is nearly all password hash, and
`uploadBlob` (1.9), which is mostly SHA-256. Rattle's build costs what rustc's does. cocoon is cheaper beyond the noise in one place, such an export (0.45).

us of CPU per request, user and system: the median of the rounds, and in brackets the least and the most. "Times less" compares the medians with Rattle's build; in its brackets stand
that build's worst round against the other's best, and the other way round. "Within the noise": in the run that had both builds their ranges overlap, so this measurement can't tell them apart.

| | reference | cocoon | ours, rustc | **ours, Rattle -O3** | reference: times less | cocoon: times less | Rattle against rustc |
|---|---|---|---|---|---|---|---|
| createRecord | 8,674 (7,415–14,319) | 684 (636–1,220) | 212 (195–350) | 197 (186–213) | 44 (35–77) | 3.5 (3.0–6.5) | within the noise |
| putRecord | 8,812 (8,033–12,675) | 811 (593–1,122) | 224 (198–273) | 207 (178–244) | 43 (33–71) | 3.9 (2.4–6.3) | within the noise |
| deleteRecord | 9,297 (7,882–12,682) | 709 (555–1,018) | 216 (191–242) | 206 (189–223) | 45 (35–67) | 3.4 (2.5–5.4) | within the noise |
| applyWrites of 10 | 18,825 (15,429–36,546) | 1,357 (998–2,437) | 386 (304–549) | 285 (257–346) | 66 (44–142) | 4.8 (2.9–9.5) | within the noise |
| applyWrites of 200 | 258,351 (188,516–438,273) | 9,593 (7,962–20,204) | 2,899 (2,204–4,841) | 2,139 (1,891–2,513) | 121 (75–232) | 4.5 (3.2–11) | within the noise |
| createRecord, 16 clients | 5,848 (4,731–9,188) | 425 (351–490) | 106 (90.6–136) | 101 (83.8–137) | 58 (35–110) | 4.2 (2.6–5.8) | within the noise |
| getRecord | 1,244 (955–1,581) | 102 (91.2–120) | 40.6 (34.2–53.7) | 31.8 (25.9–37.7) | 39 (25–61) | 3.2 (2.4–4.6) | within the noise |
| getRecord, 16 clients | 1,067 (976–1,409) | 74.4 (53.6–108) | 26.4 (19.0–40.2) | 22.2 (19.5–23.8) | 48 (41–72) | 3.3 (2.2–5.5) | within the noise |
| listRecords of 100 | 4,103 (3,393–8,454) | 331 (306–482) | 178 (154–257) | 136 (121–212) | 30 (16–70) | 2.4 (1.4–4.0) | within the noise |
| describeRepo | 1,296 (938–1,907) | 120 (103–156) | 60.2 (46.7–90.6) | 40.7 (32.7–46.0) | 32 (20–58) | 2.9 (2.2–4.8) | 0.68 times |
| getLatestCommit | 1,105 (996–1,432) | 85.1 (78.2–99.5) | 30.7 (25.3–38.6) | 24.5 (20.7–27.6) | 45 (36–69) | 3.5 (2.8–4.8) | within the noise |
| getRepo, mixed, in files | 206,806 (176,033–465,613) | 13,902 (12,784–24,008) | 12,179 (10,815–18,152) | 9,259 (8,181–11,989) | 22 (15–57) | 1.5 (1.1–2.9) | within the noise |
| getRepo, mixed, in the log | 206,806 (176,033–465,613) | 13,902 (12,784–24,008) | 35,112 (32,016–58,253) | 30,904 (30,018–41,654) | 6.7 (4.2–16) | 0.45 (0.31–0.8) | within the noise |
| getRepo, one commit each, in the log | 177,118 (154,892–297,732) | 13,633 (12,052–30,321) | 28,054 (24,687–57,215) | 25,061 (23,263–36,388) | 7.1 (4.3–13) | 0.54 (0.33–1.3) | within the noise |
| getRepo, commits of 200, in the log | 198,602 (167,606–228,147) | 11,263 (9,669–17,355) | 16,698 (14,417–23,585) | 11,529 (10,339–15,923) | 17 (11–22) | 1.0 (0.6–1.7) | within the noise |
| getRepo after a write, mixed, in files | 179,710 (154,258–474,220) | 14,628 (13,522–27,882) | 11,875 (10,525–17,207) | 9,420 (8,232–13,401) | 19 (12–58) | 1.6 (1.0–3.4) | within the noise |
| getRepo after a write, mixed, in the log | 179,710 (154,258–474,220) | 14,628 (13,522–27,882) | 36,190 (31,609–93,002) | 31,821 (25,524–77,959) | 5.6 (2.0–19) | 0.5 (0.2–1.1) | within the noise |
| getRepo after a write, one commit each, in the log | 208,595 (155,402–389,777) | 14,976 (13,118–26,025) | 27,692 (24,183–47,591) | 25,254 (23,387–50,500) | 8.3 (3.1–17) | 0.6 (0.3–1.1) | within the noise |
| getRepo after a write, commits of 200, in the log | 225,899 (150,737–324,469) | 11,740 (10,666–21,002) | 16,995 (14,664–41,666) | 11,518 (10,182–13,531) | 20 (11–32) | 1.0 (0.8–2.1) | 0.68 times |
| getBlob of 100 KB | 2,438 (1,692–4,101) | 217 (194–229) | 140 (120–190) | 110 (92.4–134) | 22 (13–44) | 2.0 (1.4–2.5) | within the noise |
| uploadBlob of 1 MB | 8,444 (6,254–48,408) | 4,107 (2,706–9,582) | 4,240 (3,530–6,680) | 4,472 (4,245–5,311) | **1.9** (1.2–11) | 0.9 (0.5–2.3) | within the noise |
| refreshSession, up to 60 sessions | 1,191 (835–2,359) | 375 (317–489) | 190 (154–355) | 143 (121–170) | 8.3 (4.9–20) | 2.6 (1.9–4.0) | within the noise |
| refreshSession, up to 2,600 sessions | 1,261 (944–2,101) | 331 (278–507) | 172 (149–360) | 129 (110–142) | 9.8 (6.6–19) | 2.6 (2.0–4.6) | 0.79 times |
| createSession | 39,110 (30,814–46,561) | 48,028 (46,124–48,730) | 21,503 (18,686–29,923) | 19,596 (18,949–24,987) | **2.0** (1.2–2.5) | 2.5 (1.8–2.6) | within the noise |
| commit to 1 consumer | 8,662 (7,749–13,545) | 656 (598–1,265) | 229 (202–379) | 206 (192–382) | 42 (20–71) | 3.2 (1.6–6.6) | within the noise |
| commit to 100 consumers | 13,071 (11,528–23,873) | 2,489 (1,562–3,865) | 1,330 (1,181–1,848) | 1,245 (1,108–1,713) | 10 (6.7–22) | 2.0 (0.9–3.5) | within the noise |
| commit of 16 clients to 100 consumers | 11,052 (9,518–15,750) | 786 (667–1,372) | 404 (332–768) | 410 (339–644) | 27 (15–46) | 1.9 (1.0–4.0) | within the noise |
| catch-up, per commit | 57.5 (45.8–87.4) | 24.2 (12.6–45.5) | 1.76 (1.28–4.03) | 1.31 (1.17–2.23) | 44 (21–75) | 19 (5.7–39) | within the noise |

**The exports** are of 10,000 records, 3.3 MB, and three repos: "mixed" has likes, posts and follows (6, 3 and 1 of ten) that came with one commit each, as most accounts have them; "one commit each" is that with posts alone; in the third 200 posts came with each
commit, which is what this table showed before, and it's the favourable shape. A commit stays in the log until the store writes the account's files, which is within 32 hours, or sooner if the index of the log takes 256 MB (`crates/store/DESIGN.md`). So what an account
has lies in files, but for its last day, and **"mixed, in files" is the row to quote**. Measured on 2026-12-19 at 40dc022, 10 rounds: the reference and ours in the log at a load of 93 to 142, cocoon at 134 to 153, ours in files at 135 to 160, in a build that writes files at 700 KB and not at 256 MB,
and is otherwise the same. The other two repos cost the same in files, 9.3 to 9.9 ms. A file that nothing was added to is a straight copy: 3.6 ms for all three, and 27 beside it from the log for the mixed one (30 rounds by turns, load 153 to 179).

The last two rows are from the day after the others too, at d0f5685, 10 rounds with a load of 85 to 104 on 48 threads, and 681 once. "Catch-up" is one consumer that asks for about a thousand commits it has missed, as a relay does when it comes back.
A run of both our builds alone, 20 minutes later, had 508 and 486 for the first of these rows and 2.2 and 2.4 for the second, so against the reference that is 23 to 27 and 24 to 44 times less.

d0f5685 costs what e251407 did: 0.97 to 1.02 times for `applyWrites`, `createRecord`, `putRecord`, `deleteRecord`, `getRecord` and `listRecords`, in 40 rounds with rustc's builds by turns (load 82 to 167). In the run just named everything
was dearer, `applyWrites` of 10 by 40%, and the older build beside it was so too: numbers from different hours can't be compared.

Beside it:

| | reference | cocoon | ours, rustc | ours, Rattle -O3 |
|---|---|---|---|---|
| idle, us of CPU per second | 514 | 240 | 45 | 25 |
| resident memory at the end, MB | 777 | 155 | 188 | 172 |

Our egress proxy and the slot around it took 0.00 us: none of these requests asks another server.

**Rattle's build keeps memory that it has freed.** Right after the start it holds 70 to 90 MB, and rustc's 7. 64 of them are one buffer in which the store has read a whole log file; glibc gives it back, and Rattle's heap keeps large blocks for the next one that
asks. By its own comment that can be 400 MB, or twice as much if the blocks shrank. So it isn't a leak, but a container's limit has to have room for it.

## Rattle's compiler against rustc

**At -O3 there is no kind in which Rattle's build is dearer beyond the noise.** That is not a race between the compilers: rustc's build is the one that we test with, and carries what a release wouldn't, such as overflow checks,
glibc's malloc, no optimisation when linking, and a system call to read the clock where Rattle's runtime asks the vDSO (41 ns).

It looked too good, so the running processes' files were compared with the programs that were meant, and the same driver was given stage 1's build, which has no optimizer: 83 times rustc's CPU for an upload of 1 MB, 31 times for a
password, 16 times for a createRecord (3 rounds, a tenth of the records, b7d5bfd). At -O3 nothing is left of that.

Two functions were worth a look in Rattle's program (`WATCH=1 tools/perf/run.sh rattle PROGRAM`):

- `password::scrypt::block_mix`, 82% of a sign-in. rustc had found vectors in it by itself, Rattle had not. Now they are in the source, and a password's hash takes both compilers the same: least of 60, 18.2 to 19 ms, from 25 to 28 with
  rustc and 23 to 31 with Rattle.
- `hash::sha256::compress_words`, 61% of an upload: 2.9 ms for 1 MB, and 2.6 with rustc. The reference's OpenSSL uses the CPU's SHA instructions and takes 0.45 ms (1.8 with those switched off), so an upload is where we gain least.
  **Rattle can't use them**: it has no intrinsics and nothing that asks the CPU what it has, and its `asm fn` says "There is no AES, SHA or ADX" (`rattle/logic/assembly/README.md`).

`tools/crypto/check.sh rattle-time COMPILER` compares what signing does for nine very different secrets, instruction by instruction, in what Rattle's compiler makes at -O3. It finds no difference on either curve, and finds both a branch and
a table lookup that were planted. It says so of a small program with the same functions, not of the server's binary.

## What was compared

- **ours, Rattle**: `tools/rattle/compile.py COMPILER --optimize 3 --link all`. Nothing checks its bounds, so its container had no network but its own loopback.
- **ours, rustc**: the same commit. `tools/rig/build.py --real store build --release` with `-C target-cpu=x86-64-v3`: optimisation level 3, **overflow checks on**, line tables, no LTO.
- Both with the real store in a folder on ext4, one event loop (`DIAMONDBACK_LOOPS=1`), rate limits off. They write no line per request.
- **reference**: the built one that `conformance/run.sh` uses, version 0.7.1 on Node 24.22.3, in production mode, rate limits off, with its log. SQLite and blobs on the same disk.
- **cocoon**: bda9519, a development version that isn't published, built as its own harness does, SQLite, with its log.
- Turning both logs off changed nothing that is larger than the spread (a run of 5 rounds; the reference's log was empty then).
- **Password hashes**: ours and the reference's are scrypt with N = 16384, r = 8, p = 1 and 64 bytes. The hash is 96% of our createSession. cocoon's is bcrypt with cost 10.
- No TLS and no compression: the client asks for none, and what a server does about that is another question.

## How

- All servers run in one container without a way out, on **one core**, the same for all. The driver runs beside them on other cores and asks only one server at a time.
- What counts is the CPU clock of the server's process, with all its threads, until the server is quiet again. The kernel's own work for a request, such as writing files back later, isn't in it, for none of them.
  Over a whole run that clock and `/proc/PID/stat` agreed within 0.5%.
- The accounts have the same records with the same keys on all sides, so **a record's CID has to be the same everywhere**, and the driver checks that. It also checks each text, order, DID, session, blob and event; every block of
  an export against its CID, all 10,000 records in it, and the tree's root against the other servers'. Nine errors planted in the answers were all found.
- Two runs with servers of their own, 10 rounds each, in random order: the reference, rustc's and Rattle's build in one, the reference, cocoon and rustc's in the other. Three more rounds came first and don't count, as Node compiles
  what it runs often; after them the reference got no faster.
- The machine was busy all the time: load 71 to 134 on 48 threads, and in the second run two rounds with 189 and 422. It makes every number larger than it has to be and the spread wide. Compare columns, not days.
- Sizes: 10,000 records of 250 bytes in the repo that is read, 1,000 in the one that is written, 100 in each of the 16 clients'.

What the requests don't show: a store of many gigabytes, reads that have to wait for the disk, and accounts with images or many follows.

## An answer waits until what came before it is on disk

Every answer to a POST and to a `com.atproto.sync` GET waits for that. **It costs waiting, and hardly any CPU.** Eight clients write as fast as they can (3,000 writes a second, against 70 at the reference), and
others ask. `getRecord` doesn't wait, so it is the control.

| ours | CPU us, no writers | CPU us beside 8 writers | the answer takes, no writers: half / 99% | beside 8 writers |
|---|---|---|---|---|
| getLatestCommit | 23.5 (22.6–26.5) | 29.8 (26.6–35.1) | 84 us / 1.5 ms | 1.8 / 12 ms |
| putRecord, refused by `swapRecord` | 53.1 (49.7–74.4) | 53.4 (40.4–64.7) | 137 us / 1.7 ms | 2.2 / 13 ms |
| getRecord | 28.8 (24.9–36.1) | 30.8 (27.4–46.6) | 98 us / 1.0 ms | 0.3 / 4 ms |

The CPU is from 64 clients that ask at once, since one is lost beside the writers: what is left after the writes, each at the price it had a moment before without the others. The time an answer takes is from one client.
At the reference the same getLatestCommit takes 17 ms beside 8 writers, and 146 ms in the worst of a hundred.

## A cost that grew without end, and is gone

While that was measured, at 2e35832, a write cost about 0.3 us more each time a repo came back to a state that it had before, as with a like that is given and taken back: ten times more after 8,000 writes. `View::find_block_by` went through all
copies of a block that were still in the log. Now the store looks at the newest one first. us per write, for each tenth of 8,000 writes to one account (`tools/perf/run.sh toggle`):

| | |
|---|---|
| before: the same record made and deleted | 371, 545, 739, 1064, 1326, 1565, 1767, 2414, 2910, 2779 |
| now: the same | 186, 184, 186, 229, 192, 183, 202, 175, 185, 187 |
| now, control: each record new | 190, 193, 185, 224, 215, 195, 193, 199, 199, 201 |

## Where the time goes

`tools/perf/run.sh profile`: samples of each thread, 1 ms of CPU apart, in rustc's build with frame pointers. They add up to 94% of what the clock says. A line is good to about a tenth.

`WATCH=1 tools/perf/run.sh rattle PROGRAM` does that for Rattle's program, from outside, as it is static, without a libc and without frame pointers. Its shares of functions are good, but a short system call that is made
often comes out too high (2.6 times in a test with known shares), and callers can't be followed behind the runtime's `_table_N`.

**getRecord**, 37.5 us (1,498 samples), at 2e35832:

| us | |
|---|---|
| 20.0 | the kernel: send 9.8, epoll_wait 4.4, preadv2 3.1, recv 2.1, clock_gettime 0.6 |
| 7.5 | malloc and free, a third of it for the account's row as CBOR |
| 1.8 | copying and comparing |
| 2.8 | the head, the event loop, the route's parameters |
| 5.4 | the rest: server 1.7, store 1.4, SHA-1 for the ETag 1.0, JSON, CBOR and text 1.3 |

**createRecord**, 216 us (1,730 samples), at 2e35832, with everything that each part calls:

| us | |
|---|---|
| 54 | the repo's commit: signing 24 (22 of it the curve), finding the place in the tree 19, new nodes, CIDs |
| 38 | the thread that writes: fdatasync 19, pwrite 6, the rest hands over and wakes. With 16 clients several commits share a sync, and fdatasync is 6 for each |
| 28 | the kernel for the connection: send 14, epoll_wait 10, recv 3 |
| 21 | the store takes the batch: encoding it, and the new entries in its maps |
| 17 | the record's checks. 13 of them looked for slurs in the record's key, which now takes less than 1 |
| 9 | the token |
| 6 | the body's JSON |
| 43 | the rest: the answer, the event, the account's rows, handing it from the thread back to the loop |

Across all of these, malloc and free are 34 us and copying 21. That is glibc's malloc, see "Looked at, and left".

**A commit to 100 consumers** (735 samples at f3787ae): 10 us for each consumer. 8.9 of them are the one `writev`, and the rest finds the event, puts the consumer on the list of those who wait, and wakes it.
A C program that does nothing but this `writev` to 100 sockets by turns takes 5.7 to 8.5 at best and 11.5 to 14 in the middle, so there the kernel is the floor too.

**getRepo of 10,000 records** in commits of 200, from the log, 17.2 ms in Rattle's build (360 exports at f3787ae, in an hour when all took longer, so the shares count): finding and reading the tree's nodes 6.3, the records 3.2, the socket 2.8, taking the nodes apart 1.5,
the sums 0.8, the allocator 1.6 in all of these. The nodes came one by one, 2,683 of 2,783 reads. Now those that are within 8 KB come together: 539 reads.

With one commit for each record that doesn't help, as a commit's records and nodes lie among everything else that came then: 3,130 reads with 53 MB for one collection, 9,608 with 27 MB for the mixed repo, and in Rattle's build more than half of the time is in the kernel. cocoon doesn't walk the tree: it sends the account's
rows as they lie. We walk it, so that every block is one of the repo as it is now.

**The smallest requests** (at 392076f in rustc's build, scaled to the least time without the sampler, good to 10–20%):

| us | describeServer | getSession |
|---|---|---|
| the kernel: send 6 to 6.6, epoll_wait 3, recv 1, futex, clock, one preadv2 for getSession | 10.8 | 12.3 |
| the head, route and parameters | 0.8 | 1.1 |
| the event loop | 1.3 | 1.3 |
| the job around the handler | 1.5 | 1.5 |
| the token | - | 3.2 |
| the account's row | 0.1 | 1.5 |
| the answer: JSON, headers, ETag | 2.0 | 2.4 |
| all | 16.6 | 23.5 |

Two of these calls are gone since. The futex woke somebody even if nobody waited, and reading the clock is a system call in rustc's build only. With that and the token's headers known by their letters we
measured half a microsecond less for each of describeServer, getSession and getRecord, in 400 pairs; a binary against itself differs by nearly as much, so more can't be claimed.

A C program that makes the same five calls and nothing else takes 10.3 us. So for one connection the kernel is the floor, and a server can only get beneath it by doing several requests at each turn: with 16 connections describeServer
takes 12.3.

## What was done, and what is left

rustc's build before (2e35832) and at the time of the table above, medians of two days' runs, so good to a tenth or so:

| | what it brought, us | where |
|---|---|---|
| 1. The newest copy of a block is looked at first | no cost that grows (see above) | store |
| 2. What lies side by side is read with one call | getRepo 26,630 to 16,598 | store |
| 3. A keyed tag instead of SHA-1 as the ETag | listRecords 413 to 171, together with 2 | hash, server |
| 4. Slurs are looked for only where one can begin: 11.8 to 0.37 for a record's key | applyWrites of 200: 5,635 to 2,735; of 10: 527 to 343; createRecord 231 to 210 | server |
| 5. A refresh looks at 4 other sessions and not at 200 | refreshSession 552 to 164 with many sessions, 261 to 188 with few | server |
| 6. Salsa20 on vectors in scrypt | createSession 32,251 to 21,097 | password |
| 7. An export's nodes that are within 8 KB are read together | getRepo of commits of 200: 0.8 times, in pairs | store |

Left, by gain, none of it tried:

- **An account's new records from the log**, if they came one by one: 31 ms for 10,000, against 9 from files. It matters for those who wrote much within the last day, such as a bot.
- **Single reads of a write**: a createRecord makes 7.6, at 0.7 to 1.0 us each.
- **SHA-256**, for uploads: with the CPU's instructions 1 MB would take 0.45 ms and not 2.9, but Rattle's compiler has to know them first. OpenSSL's code without them
  takes 1.8, so perhaps a third less is possible in ours too.

Looked at, and left:

- **Several events in one call.** Those that are there together go together already: up to 15 in one `writev`, and 9 on average with 16 clients that write and 100 consumers (strace). An event that comes alone goes out at once, one call for each
  consumer, and nothing waits for more to come. With room for 48 a catch-up took some 8% less in 170 pairs, 0.15 to 0.2 us per commit, and nothing else changed.
- **How near things have to be to be read together**, in the store (pairs, so the ratio counts). The tree's nodes: 8 KB makes an export of commits of 200 cost 0.79 to 0.83 times what it did, and leaves one commit each as it was; with 32 KB that one got 1.05 dearer, as it read 80 MB and not 51.
  The records: 2 KB and not 8 makes one commit each 1.3 to 1.4 times dearer.
- **Fewer allocations.** A createRecord in a small repo makes 236 (server 61, json 40, mst 39, store 38, http 20, repo 13, the others 26), and no place makes more than 13. In rustc's build they are 34 us, but that is
  glibc. Rattle's own heap takes 6 of a createRecord's 197, and 1.1 to 2 us for the same sizes in a program that does nothing else (glibc: 2.5 to 3.2). So with half of them gone a write would be 1.5% cheaper.
- **scrypt's xor with the old block and the mixing in one pass**, so that the CPU could calculate while it waits for memory. Least 18.5 to 19.4 ms against 18.2 to 18.9 without.

The token's HMAC key is kept ready: 0.2 us less for each request with a token by the least of 14 runs, 0.3 by the median, on `verify_hs256` alone.

**createSession can't get to 4 times less**: with the same scrypt parameters the hash alone costs half of what the reference pays for all of it, and weaker parameters aren't worth it. An upload can't either, without the SHA instructions.

## Again

```bash
# needs cocoon's conformance harness, which isn't published yet (WORKING.md)
tools/perf/run.sh build && tools/perf/run.sh start
tools/perf/run.sh measure -rounds 10             # about 25 minutes: the reference, cocoon and ours from rustc
SERVER=OURS-FROM-RUSTC tools/perf/run.sh rattle OURS-FROM-RATTLE -rounds 10    # the reference and both of ours, without a network
tools/perf/table.py RAW.json...                  # --trend shows each round
tools/perf/run.sh compare BEFORE AFTER           # two builds of ours, for a change that should make something cheaper
tools/perf/run.sh profile
```

The exports of the table are from runs with `-only` and their six kinds. Those repos came one commit at a time, 160 MB of log with the rounds, and with all the other kinds after them the store might start to write files in the middle.
