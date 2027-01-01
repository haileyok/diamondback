# CPU time per request

Measured on 2026-12-22 with `tools/perf`, at 6ac320f, on one core of an x86-64 server. The goal is at least 4 times less CPU than the reference PDS.

**What stands under "cocoon" is a development version that isn't published**, so nobody else can repeat its columns so far, nor run `tools/perf`, which also needs cocoon's conformance harness.

**"ours" is what Rattle's own compiler makes** (stage 5 of the bootstrap, `--optimize 3 --checked`): indices and arithmetic are checked while it runs, as in the program that we serve.
"the 18th's program" is what this table was about before, of 2026-12-18 and without those checks, measured again beside the others. 3691343 is this repository's first commit, whose program is measured with the checks.

## The result

In short: a write costs 36 to 103 times less than at the reference (9 times with 100 consumers, 41 if 16 clients write at once), an event that a relay catches up on about 37 times less, most reads 13 to 45 times, a request with a DPoP proof 16, a refresh 7 to 8. An export of an account that wrote everything within the last day costs 7 to 9 times less, or
20 if it came in commits of 200, and once the data are in the account's files 22. **Three kinds miss the goal:** `uploadBlob` (1.3), which is mostly SHA-256, `createSession` (1.8), which is nearly all password hash, and a commit to 1,000 consumers (3.9), where nine tenths are the kernel's sends. cocoon is cheaper for those exports (0.5 to 0.6), and for a commit to 1,000 consumers (0.7).

**Against this repository's first commit** a createRecord takes 0.90 of the CPU, a refresh 0.88, an upload 0.89, exports 0.73 to 0.87 and a request with a DPoP proof 0.55. **Against the program of 2026-12-18** writes take 0.93 to 0.96 and exports 0.64 to 0.92, but ten kinds are 2 to 7% dearer: a compressed list (1.07), getSession and a catch-up (1.06), `applyWrites` of 200 (1.05), and others by less. That
program didn't check its indices and sums while it ran, and this one does. Idle it takes more than both, see "Beside it".

us of CPU per request, user and system: the median of the rounds, and in brackets the least and the most. "Times less" compares the medians with ours; in its brackets stand our worst round against the other's best, and the other way round.
The last two columns are the median of what each round's own two numbers give, and in brackets their middle half: below 1, today's program is cheaper. They say more than the medians, as both were measured within seconds of each other. **A build against itself gave 0.93 to 1.07 there** for nearly all kinds,
in two runs of eight rounds with four copies of it, and 0.89 to 1.12 for the worst. So whatever lies between those is noise.

| | reference | cocoon | the 18th's program | ours | reference: times less | cocoon: times less | against the 18th's | against 3691343 |
|---|---|---|---|---|---|---|---|---|
| createRecord | 6,109 (5,389–6,954) | 587 (494–676) | 180 (156–202) | **168 (154–195)** | 36 (28–45) | 3.5 (2.5–4.4) | 0.95 (0.93–0.98) | 0.90 (0.87–0.95) |
| putRecord | 6,880 (4,854–7,731) | 666 (605–706) | 192 (174–271) | **176 (163–292)** | 39 (17–47) | 3.8 (2.1–4.3) | 0.94 (0.89–0.95) | 0.90 (0.87–0.96) |
| deleteRecord | 6,889 (4,595–7,266) | 614 (514–669) | 183 (168–281) | **170 (155–187)** | 40 (25–47) | 3.6 (2.7–4.3) | 0.93 (0.86–0.95) | 0.90 (0.85–0.93) |
| applyWrites of 10 | 13,887 (12,973–14,455) | 1,055 (842–1,558) | 279 (249–441) | **260 (238–345)** | 53 (38–61) | 4.1 (2.4–6.5) | 0.95 (0.87–1.01) | 0.94 (0.92–0.97) |
| applyWrites of 200 | 200,284 (159,161–253,211) | 8,646 (7,895–13,012) | 1,882 (1,691–2,244) | **1,947 (1,795–2,270)** | 103 (70–141) | 4.4 (3.5–7.3) | 1.05 (1.01–1.11) | 0.98 (0.95–1.03) |
| createRecord, 16 clients | 4,055 (3,767–4,424) | 452 (333–522) | 107 (85.0–116) | **99.1 (83.8–145)** | 41 (26–53) | 4.6 (2.3–6.2) | 0.96 (0.89–0.99) | 0.92 (0.87–0.94) |
| getRecord | 984 (949–1,079) | 92.7 (81.4–97.2) | 28.5 (24.6–34.5) | **29.6 (23.7–38.0)** | 33 (25–46) | 3.1 (2.1–4.1) | 1.03 (0.96–1.08) | 0.99 (0.92–1.04) |
| getRecord, 16 clients | 896 (765–1,024) | 55.4 (46.9–67.5) | 18.6 (13.7–24.4) | **19.8 (17.6–24.3)** | 45 (31–58) | 2.8 (1.9–3.8) | 1.04 (1.00–1.08) | 1.01 (0.97–1.07) |
| listRecords of 100 | 2,820 (2,509–3,191) | 230 (214–256) | 122 (110–132) | **122 (108–135)** | 23 (19–29) | 1.9 (1.6–2.4) | 1.00 (0.96–1.05) | 0.98 (0.96–1.00) |
| listRecords of 100, compressed | 2,942 (2,812–3,810) | 317 (284–460) | 150 (139–161) | **159 (151–180)** | 18 (16–25) | 2.0 (1.6–3.1) | 1.07 (1.04–1.09) | 0.99 (0.96–1.00) |
| describeRepo | 978 (933–991) | 108 (94.5–114) | 36.9 (31.5–41.4) | **34.8 (28.1–44.5)** | 28 (21–35) | 3.1 (2.1–4.1) | 0.97 (0.90–1.02) | 0.92 (0.89–0.94) |
| resolveHandle | 328 (313–356) | 147 (138–166) | 23.0 (19.8–27.2) | **22.5 (20.4–25.7)** | 15 (12–17) | 6.5 (5.3–8.1) | 1.03 (0.94–1.04) | 0.97 (0.92–1.01) |
| getLatestCommit | 918 (887–1,006) | 82.6 (74.3–92.4) | 23.2 (20.8–30.2) | **23.9 (19.9–29.3)** | 38 (30–51) | 3.5 (2.5–4.6) | 1.02 (0.97–1.03) | 0.94 (0.90–0.98) |
| getRepo, mixed | 165,112 (162,219–222,227) | 10,423 (9,191–20,869) | 26,192 (24,982–26,988) | **19,372 (16,662–23,959)** | 8.5 (6.8–13) | 0.5 (0.4–1.3) | 0.74 (0.71–0.81) | 0.73 (0.70–0.83) |
| getRepo, mixed, in files | 165,112 (162,219–222,227) | 10,423 (9,191–20,869) | – | **7,604 (6,807–8,263)** | 22 (20–33) | 1.4 (1.1–3.1) | – | 0.80 (0.76–0.84) |
| getRepo, one commit each | 148,161 (125,015–161,371) | 10,076 (9,400–20,581) | 18,620 (17,580–20,501) | **17,313 (15,951–18,241)** | 8.6 (6.9–10) | 0.6 (0.5–1.3) | 0.92 (0.89–0.93) | 0.87 (0.85–0.90) |
| getRepo, commits of 200 | 166,352 (146,592–176,013) | 9,378 (8,073–10,311) | 12,918 (12,271–13,910) | **8,210 (7,437–9,733)** | 20 (15–24) | 1.1 (0.8–1.4) | 0.64 (0.63–0.66) | 0.80 (0.76–0.84) |
| getRepo after a write, mixed | 148,532 (129,285–214,249) | 11,067 (9,893–44,357) | 25,901 (21,868–27,594) | **19,686 (15,872–24,115)** | 7.5 (5.4–13) | 0.6 (0.4–2.8) | 0.76 (0.73–0.84) | 0.74 (0.71–0.81) |
| getRepo after a write, mixed, in files | 148,532 (129,285–214,249) | 11,067 (9,893–44,357) | – | **7,768 (6,978–9,089)** | 19 (14–31) | 1.4 (1.1–6.4) | – | 0.80 (0.78–0.91) |
| getRepo after a write, one commit each | 156,808 (132,935–184,857) | 10,251 (8,582–17,136) | 18,792 (17,308–20,515) | **17,071 (15,267–21,210)** | 9.2 (6.3–12) | 0.6 (0.4–1.1) | 0.92 (0.86–0.95) | 0.88 (0.85–0.91) |
| getRepo after a write, commits of 200 | 163,395 (142,561–175,291) | 9,732 (9,019–17,228) | 12,988 (12,194–13,792) | **8,539 (7,926–9,394)** | 19 (15–22) | 1.1 (1.0–2.2) | 0.65 (0.64–0.67) | 0.82 (0.79–0.85) |
| getBlob of 100 KB | 2,162 (1,403–2,777) | 166 (152–195) | 84.0 (70.0–99.1) | **81.9 (69.7–93.9)** | 26 (15–40) | 2.0 (1.6–2.8) | 0.96 (0.92–1.00) | 0.96 (0.93–1.01) |
| listBlobs of 500 | 1,248 (1,218–2,093) | 692 (615–778) | 180 (161–191) | **183 (164–197)** | 6.8 (6.2–13) | 3.8 (3.1–4.7) | 1.03 (0.99–1.08) | 0.96 (0.94–0.99) |
| uploadBlob of 1 MB | 5,069 (4,340–7,566) | 3,727 (1,554–4,026) | 4,444 (4,067–4,769) | **3,965 (2,797–4,351)** | 1.3 (1.0–2.7) | 0.9 (0.4–1.4) | 0.90 (0.87–0.93) | 0.89 (0.88–0.90) |
| getSession | 391 (374–419) | 110 (99.8–121) | 27.7 (23.5–34.3) | **29.4 (25.5–33.3)** | 13 (11–16) | 3.7 (3.0–4.7) | 1.06 (1.03–1.09) | 0.95 (0.92–1.06) |
| getSession, OAuth with DPoP | 1,604 (1,509–2,319) | 279 (255–334) | – | **97.6 (88.3–106)** | 16 (14–26) | 2.9 (2.4–3.8) | – | 0.55 (0.53–0.57) |
| getPreferences | 932 (859–977) | 127 (114–170) | – | **44.5 (39.4–52.8)** | 21 (16–25) | 2.9 (2.2–4.3) | – | 0.99 (0.90–1.01) |
| putPreferences | 2,337 (1,961–2,568) | 213 (191–283) | – | **107 (83.7–135)** | 22 (15–31) | 2.0 (1.4–3.4) | – | 0.96 (0.92–1.00) |
| a request to the AppView | 1,405 (1,329–1,544) | 271 (244–364) | – | **113 (93.0–125)** | 12 (11–17) | 2.4 (2.0–3.9) | – | 0.98 (0.95–1.00) |
| refreshSession, up to 60 sessions | 853 (732–878) | 306 (269–349) | 122 (103–164) | **116 (103–149)** | 7.4 (4.9–8.6) | 2.6 (1.8–3.4) | 0.98 (0.91–1.00) | 0.89 (0.85–0.91) |
| refreshSession, up to 2,600 sessions | 874 (863–937) | 306 (283–334) | 115 (101–167) | **112 (96.1–128)** | 7.8 (6.8–9.7) | 2.7 (2.2–3.5) | 0.98 (0.94–1.01) | 0.88 (0.85–0.90) |
| createSession | 34,817 (33,187–35,682) | 48,788 (47,710–51,030) | 19,121 (18,404–20,645) | **19,768 (18,358–20,203)** | 1.8 (1.6–1.9) | 2.5 (2.4–2.8) | 1.03 (1.01–1.04) | 1.00 (0.98–1.01) |
| commit to 1 consumer | 6,122 (5,092–7,844) | 609 (526–665) | 189 (177–227) | **175 (168–231)** | 35 (22–47) | 3.5 (2.3–4.0) | 0.94 (0.91–0.95) | 0.89 (0.87–0.92) |
| commit to 100 consumers | 10,329 (9,084–11,346) | 1,725 (1,440–2,359) | 1,128 (1,091–1,290) | **1,118 (1,042–1,318)** | 9.2 (6.9–11) | 1.5 (1.1–2.3) | 0.97 (0.96–1.01) | 0.97 (0.96–0.99) |
| commit to 1,000 consumers | 44,931 (40,475–47,705) | 8,515 (6,566–11,972) | 11,635 (10,870–12,445) | **11,528 (10,158–12,751)** | 3.9 (3.2–4.7) | 0.7 (0.5–1.2) | 1.00 (0.98–1.02) | 1.02 (0.99–1.03) |
| commit of 16 clients to 100 consumers | 6,852 (6,447–8,241) | 683 (595–808) | 330 (298–355) | **318 (276–349)** | 22 (18–30) | 2.1 (1.7–2.9) | 0.98 (0.94–0.99) | 0.97 (0.92–0.99) |
| catch-up, per commit | 48.5 (40.1–56.7) | 25.1 (15.9–37.2) | 1.20 (1.02–1.95) | **1.32 (0.92–1.74)** | 37 (23–62) | 19 (9.2–41) | 1.06 (0.91–1.22) | 1.01 (0.90–1.13) |

**The exports** are of 10,000 records, 3.3 MB, and three repos: "mixed" has likes, posts and follows (6, 3 and 1 of ten) that came with one commit each, as most accounts have them; "one commit each" is that with posts alone; in the third 200 posts came with each
commit. All of them come from the log. An account's records stay there until the store writes the account's files, which is within 32 hours, or sooner if the index of the log takes 192 MB. So what an account has lies in files, but for its last day.
**What an export costs then is in the two rows "in files"**, from a build that writes files at 700 KB and is otherwise the same.

"Catch-up" is one consumer that asks for about a thousand commits it has missed, as a relay does when it comes back. In "a request to the AppView" the server signs a token and passes the request on; the harness's AppView answers at once, and what our egress proxy takes isn't in it.
"OAuth with DPoP" is the same request as the one above it, by an app that has a token and signs each request.

Beside it:

| | reference | cocoon | the 18th's program | 3691343 | ours |
|---|---|---|---|---|---|
| idle, us of CPU per second | 398 | 171 to 394 | 16 to 24 | 24 to 208 | 41 to 49 |
| resident memory at the end of a run, MB | 892 | 334 to 376 | 214 to 216 | 120 to 125 | 133 to 139 |
| the program, MB | – | 56.2 | 5.7 | 8.0 | 9.5 |

These are the least and the most of the three runs, of which the reference was in one. The 208 was in one of them, and the others had 24 and 31. Ours took more than that because one thread more looked each second whether the operator had begun a round through all identities, and two looked every five seconds for what had to
go out about spaces: three calls of the system a second, and not 1.4. Since then no thread looks for anything, see "A small server at rest".

## Many clients on many cores

Everything above is one core. This is the server with 4 cores of two threads each, and 64 clients that each ask for the next thing as soon as they have an answer, each over one connection and, if they write, each in an account of its own. The driver and other work had the rest of the machine, at a load of 20 to
37. Medians of four runs of 3 s, by turns with the program from before the change (`tools/perf`, `-spread`):

| 8 event loops | before | now |
|---|---|---|
| createRecord, a second | 12,600 (11,300–19,900) | **27,400 (23,500–35,200)** |
| half of them within | 4.1 ms | 1.8 ms |
| nine reads and a write, by turns | 41,100 (39,500–41,400) | **131,500 (82,600–226,200)** |
| half of them within | 1.38 ms | 0.18 ms |
| getSession | 120,400 (57,900–208,600) | **181,500 (129,600–239,300)** |

With 16 clients it is about twice as many, too. **Before, more loops brought next to nothing:** all of them wait for new connections, Linux wakes the same one each time as long as that one sleeps, and it kept whomever it accepted. So behind a proxy, which keeps its connections, one core did nearly all
the work. Now each connection goes to the loop with the fewest, unless that one has been at a single turn for more than 10 ms. The loops share one budget of memory for requests, of which each may have what the others leave. The one-client numbers above don't change by it.

A request costs more CPU than when it has a core for itself, a createRecord 96 us and not 60 to 70: two threads share each core here, and at 27,000 writes a second a tenth of the time goes to waiting for the lock of the store's index, which a write holds while it notes where its records are.

**Several loops on a single core are a loss.** An event for 100 consumers then costs 1.16 times as much as before, since each loop that has some of them is woken. `DIAMONDBACK_LOOPS` is one for each core unless it is set, and a container that gets less of the processor than the program can see should set it.

## A small server at rest

Measured on 2027-01-01 on a machine with 48 processors and other work, ext4 on an NVMe disk, with one account, 31 records and consumers of the firehose that answer pings. "Before" is e5f31db, built by `compile.py --checked`, and "now" a file that `build-proved` made.

| | before | now |
|---|---|---|
| from the start of the process to its first answer, after a stop: ms | 41.8 (38.4–42.6) | **5.6 (5.4–5.9)** |
| after a SIGKILL right behind the start | 61.0 (59.2–61.6) | **5.5 (5.0–10.1)** |
| after 12 s of rest and a SIGKILL, with the program and the data out of the kernel's cache | 73.3 (71.1–75.6) | **12.4 (12.3–14.3)** |
| wake-ups of any thread a second, with one consumer | 3.7 | **0.08** |
| with four | 6.8 | **0.23** |
| CPU a day at that rate, with one consumer: s | 20 | **0.5** |
| with four | 34 | **1.4** |
| a createRecord and the 12 s of rest behind it: ms of CPU | 5.3 | **1.4** |

Medians of 5 and 11 starts, with the least and the most; what is at rest was watched for three minutes before, and for five now.

- **What is left at rest are pings**, one to each consumer after 36 to 45 s in which it said nothing. Each wakes its loop twice, for the ping and for the answer. So 20 s without one have no wake-up at all.
- A start is this quick only if the log was at rest when the process ended ("Opening after a crash" in [crates/store/DESIGN.md](../crates/store/DESIGN.md)). A kill within some 10 s of the last write still costs the log's last file, written again: up to 70 ms here.
- The egress proxy beside it wakes up twice a minute, 0.2 s of CPU a day. Before, Go's collector ran every two minutes whether there was garbage or not, and that was 3 s a day (`Resting`, conformance/egress/proxy/rest.go).

**A day of one person**, as we made it up: 1,500 requests of 30 KB that go on to the AppView, 55 new records and 5 that go, 4 uploads of 500 KB, a sign-in, 12 refreshes, and 219 others, 18 ms apart, with four consumers. All of these together take 0.65 s of CPU here, and 1.6 s in the egress proxy, nearly all of it for
the 1,500: 0.35 ms each here and 1.07 there, where TLS is. So that is some 4 s for the day, with what both take at rest.
**With `DIAMONDBACK_LOOPS=1` and `GOMAXPROCS=1` for the egress proxy it is 2.4 s:** the pings are then sent by one loop instead of four (0.6 s a day), and a request in the proxy doesn't go from thread to thread (0.67 ms). For a few people that is enough.

## Memory, disk and start

By `several.sh .. -- -small -connections 1000,10000 -fill 1000000` and `start.py`. The records are those of the mixed repo, 353 bytes each with their share of the tree, 200 with each commit.

| | the 18th's program | 3691343 | ours |
|---|---|---|---|
| resident without a connection, MB | 106 | 26 | 32 |
| with 1,000 that wait for their next request | 106 | 26 | 32 |
| with 10,000 | 108 | 31 | 36 |
| with 1,000 consumers of the firehose | 109 | 29 | 35 |
| 1,000,000 records written, 200 with each commit: CPU, s | 18.1 | 21.5 | 20.9 |
| right after that, resident, MB | 395 | 282 | 489 |
| on disk then, MB: the account's files, the log, its index | 319, 805, 98 | 382, 872, 103 | 382, 872, 102 |
| a start with that: CPU, s | 0.25 to 0.31 | 0.37 to 0.48 | 0.36 to 0.43 |
| to the first answer, s | 0.4 to 1.8 | 1.0 to 1.9 | 0.6 to 2.3 |
| resident after it, MB | 261 | 180 | 180 |

- **A record takes 382 bytes in the account's files**, for 353 of its own. Before its log is a day old it's there too, with 872, and its index with 102.
- What is resident after so many writes is mostly memory that has been freed and that Rattle's heap keeps for the next large block, so it says little: 3691343 had 204, 282 and 301 in three runs, and ours 318, 332 and 489 in builds that hardly differ.
- The first connections take nothing that one could see, as the heap still has what it freed after the start. A connection that waits for its client's next request keeps no buffer.
- There are places for 1,024 consumers of the firehose, so 10,000 of those can't be tried.
- The log keeps the events of 25 hours for those who come back, and only what is older goes. So after an import the records are on the disk twice for a day.
- A start reads the newest checkpoint and what the log has behind it. After a kill there may be 128 MB of that.

## Where the time goes

**A createRecord makes nine calls of the system,** and it was nineteen: `recvfrom`, `futex` to wake the thread that writes, `epoll_wait`; there `pwrite`, `fdatasync`, a `write` to the eventfd, `futex` to wait again; and `epoll_wait` and `sendto`. A C program that does these and nothing
else, with the same 8 KB, takes 48 to 57 us, of which 25 to 33 are the disk's (`pwrite` and `fdatasync`) and 9 the two threads'. That is the floor of a client who writes alone. A createRecord, 167 us in this run, by samples 1 ms apart:

| | us |
|---|---|
| the kernel, of which 34 are for threads and loops that wait and are woken, 22 for the disk and 10 for the socket | 66 |
| signing the commit, without the hash of the nonce: 64 additions of points, an inverse in each field | 24 |
| SHA-256 of the record, the new nodes, the commit, the nonce (RFC 6979) and the token's MAC: 87 blocks | 11 |
| new entries in the maps of what the log has: about 14, each in another place of a tree that isn't in the processor's caches | 11 |
| memory | 8 |
| all else: HTTP, JSON, CBOR, the lexicon, the tree, the batch and its sums, none above 4 | 47 |

By instructions it looks different: of the program's own 750,000 the signature has 42% and SHA-256 25%, with the nonce in both. But those wait for nothing. What is left is a third of the instructions and most of the time, as between two requests the core does something else, and the caches forget us.

**An export of the mixed repo** reads 69 MB of the log with 530 calls, and that is about 30% of its time. It was 9,600 calls and 27 MB, and 58%. The socket takes a tenth, and the sums, finding each node's place, and putting the answer together a tenth each.

**An upload** is SHA-256 to seven tenths, see below. The kernel has most of the rest: taking 1 MB from the socket, writing it to a file, and the two syncs.

**A sign-in** is scrypt to 96%. With the same parameters OpenSSL's hash takes 40 ms and ours 18, by turns on one core.

## What was done on 2026-12-22

Each step was compared with the build before it, both on one core and asked by turns, 5 to 25 rounds, at a load of 50 to 250 on 48 threads. The ratio is that of the rounds.

| | what it brought | where |
|---|---|---|
| 1. What stands all over the log is read from its end to its beginning, much at once and the tree's nodes along with the records | getRepo, mixed: 0.73 to 0.80 | store, `gathered.rt` |
| 2. A walk copies a record once and not three times, and reads a node by its bytes and not by its items | getRepo, commits of 200: 0.80 to 0.87; one commit each: 0.90 | store, `export.rt`, `node.rt` |
| 3. Nodes that the last commits have made stay in memory: eight reads less for a write | with 4 and 5: createRecord, putRecord and deleteRecord 0.90 to 0.94, applyWrites of 10 0.91 | store, `nodes.rt` |
| 4. The thread that writes is woken after the lock is free that it needs first, and nobody is woken who doesn't wait. A loop doesn't read the eventfd that woke it | four calls less for a write | store, `log.rt`; http |
| 5. The log's next file is filled with 256 KB at a time and not 1 MB | `pwrite` and `fdatasync` of 8 KB: 23.7 us to 18.7 in a C program. Too little to see in a createRecord | store, `recovery.rt` |
| 6. Methods are looked for by their length, header names checked with a table of bits, clients looked up once, the account's row read once for each request | getLatestCommit: 50,600 instructions to 42,200 | server, http |
| 7. What a request has found out so far is in a box. It had grown to 16 KB, and was copied at each hand-over | 5,000 to 7,000 instructions for each request | server |
| 8. Session tokens are signed with a key whose first blocks are hashed, the row of known networks is read once, and a list of four keys takes four from the map and not 64 | refreshSession: 305,000 instructions to 230,000 | token, server, store |
| 9. A key that signs request after request gets a table of its multiples, 16 KB | a request with a DPoP proof: 177 us to 98 | curve, oauth, server |
| 10. SHA-256: a round carries on in which bits two of its words differ, four words of a block are loaded at once, and the schedule rotates two words with one shift. Proved again | 64 KB: 204 us to 168. uploadBlob 0.89 to 0.92 | hash |
| 11. A connection goes to the event loop with the fewest, whichever has accepted it | with many clients and 8 loops 1.5 to 3.2 times as many requests, see "Many clients on many cores" | http, `places.rt` |
| 12. The old records that a batch changes or deletes are read together, and a single one once and not twice | applyWrites of 200 deletes: 882 us to 682 | server, `write.rt`; store, `view.rt` |
| 13. The last 4 MB of the log stay in memory | refreshSession: 5% fewer instructions, the kernel's among them. Most others: nothing that we could measure | store, `log.rt` |
| 14. The disk's thread is woken only once the index's lock is free, an account is looked up once for each request, and the nodes in memory have 16 locks | createRecord with 64 clients: 3 to 4% less | store, server |

**Not reached:** we wanted 30% less for a createRecord, an upload, and what a sign-in does beside its hash. A createRecord and an upload got a tenth each. Of a createRecord four tenths of what is left are the kernel's, and most of the rest is the signature and the hashes that the protocol asks for. An upload is nearly all hash. A sign-in's part without the hash is 4% of it, and what we gained there is within the noise.

## Looked at, and left

- **What a profiler says of calls of the system.** One that traces each call makes them look dearer than they are. With it 54% of a createRecord seemed to be the kernel's, and 35% without, the same load by turns; of a refreshSession 72% and 47%. Step 13 came from such a number, and brought much less than that had promised.

- **SHA-256** is computed with ordinary instructions here, and 64 KB take 168 us; by turns on the same core OpenSSL takes 134 in the same way, and 27.5 with the processor's own instructions for it.
- **The kernel can compute SHA-256 for a program** (`AF_ALG`), with those instructions and even from a file that it has in its cache. We haven't measured it. But it's a way into the kernel that a sandbox should rather close.
- **A hash table in place of the tree for what the log has by digest.** In a try a createRecord took 0.83 times what it did at first, against 0.91 without, and an export about a tenth less. But when the table of a large account doubles everybody who writes waits for tens of
  milliseconds, and it isn't one of the maps that our proofs know. It is the largest thing left for a write.
- **The sums on vectors.** For blocks of 300 to 1,000 bytes, as records and nodes have them, putting the lanes together again costs what they save.
- **`O_DIRECT` for the log:** 40 us and not 49 for the C program above. Then the kernel's cache doesn't have what was just written, and firehose, reads and exports live on that.
- **Fewer additions for a signature,** with tables for 6 bits and not 4: 43 and not 64 of them, so about 4 us less, for 90 KB of tables and new proofs about them.
- **More of the log at once for an export.** With 512 KB of records the mixed repo costs 1.3 times what it does with 4 MB, and with one collection it is the other way round, 0.95. So the export looks first how its records stand.
- **To gather the records of a repo with one collection and a commit for each** as those of the mixed one. They stand 8 KB apart in their order. A call for each takes 1.1 us here, and to copy the 8 KB to the next takes 1.2. So both ways took the same time in 25 turns on the same data (0.90 and 0.88 of what it was), and this one
  needs less memory.

## An answer waits until what came before it is on disk

Measured on 2026-12-18, and not again since.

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

On 2026-12-18 a write cost about 0.3 us more each time a repo came back to a state that it had before, as with a like that is given and taken back: ten times more after 8,000 writes. `View::find_block_by` went through all
copies of a block that were still in the log. Now the store looks at the newest one first. us per write, for each tenth of 8,000 writes to one account (`tools/perf/run.sh toggle`):

| | |
|---|---|
| before: the same record made and deleted | 371, 545, 739, 1064, 1326, 1565, 1767, 2414, 2910, 2779 |
| now: the same | 186, 184, 186, 229, 192, 183, 202, 175, 185, 187 |
| now, control: each record new | 190, 193, 185, 224, 215, 195, 193, 199, 199, 201 |

## Rattle's compiler against rustc

On 2026-12-18 the same commit was built by both, at the highest level of optimisation. **There was no kind in which Rattle's build was dearer beyond the noise,** and two in which it was cheaper by a third. That is no race between the compilers: rustc's build is the one that we test with, and
carries what a release wouldn't, such as overflow checks in all crates and glibc's malloc. Rattle's stage 1, which has no optimizer, took 83 times rustc's CPU for an upload of 1 MB. The checks at run time that `--checked` adds cost nothing that could be told from noise, on that day and on
2026-12-22.

`tools/crypto/check.sh rattle-time COMPILER` compares what signing does for nine very different secrets, instruction by instruction, in what Rattle's compiler makes at -O3. It finds no difference on either curve, and finds both a branch and a table lookup that were planted. It says so of a small
program with the same functions, not of the server's binary.

## What was compared

- **ours**: `tools/rattle/compile.py COMPILER --checked --link --optimize 3 all`, with the real store in a folder on ext4, one event loop (`DIAMONDBACK_LOOPS=1`), rate limits off, OAuth open to any app. It writes no line per request.
- **reference**: the built one that `conformance/run.sh` uses, version 0.7.1 on Node 24.22.3, in production mode, rate limits off, with its log. SQLite and blobs on the same disk.
- **cocoon**: f57c83d, a development version that isn't published, built as its own harness does, SQLite, with its log.
- **Password hashes**: ours and the reference's are scrypt with N = 16384, r = 8, p = 1 and 64 bytes. cocoon's is bcrypt with cost 10.
- No TLS. Nothing is compressed but in the row that says so: the client asks for it only there.

## How

- All servers run in one container without a way out, on **one core**, the same for all. The driver runs beside them on other cores and asks only one server at a time.
- What counts is the CPU clock of the server's process, with all its threads, until the server is quiet again. The kernel's own work for a request, such as writing files back later, isn't in it, for none of them.
  Over a whole run that clock and `/proc/PID/stat` agreed within 0.5%.
- The accounts have the same records with the same keys on all sides, so **a record's CID has to be the same everywhere**, and the driver checks that. It also checks each text, order, DID, session, blob and event; every block of
  an export against its CID, all 10,000 records in it, and the tree's root against the other servers'. Nine errors planted in the answers were all found, in 2026-12-18's kinds.
- All servers stood beside each other and were asked in random order, in three containers of 6 rounds each, where our programs were started in another order each time. The reference was in the first one only. Two or three more rounds came first each time and don't count, as Node compiles what it
  runs often; after them the reference got no faster.
- **The machine was busy all the time:** load 50 to 148, half of the time below 81, on 48 threads. That makes every number larger than it has to be and the spread wide: in a quieter hour of the same day the program of the 18th took 147 us for a createRecord and 3.2 ms for an upload. Compare columns, not days.
- Sizes: 10,000 records of 250 bytes in the repo that is read, 1,000 in the one that is written, 100 in each of the 16 clients'.

What the requests don't show: a store of many gigabytes, reads that have to wait for the disk, and accounts with images or many follows.

## What was done before

On 2026-12-18, with rustc's builds before and after, medians of two days' runs, so good to a tenth or so:

| | what it brought, us | where |
|---|---|---|
| The newest copy of a block is looked at first | no cost that grows (see above) | store |
| What lies side by side is read with one call | getRepo 26,630 to 16,598 | store |
| A keyed tag instead of SHA-1 as the ETag | listRecords 413 to 171, together with the one before | hash, server |
| Slurs are looked for only where one can begin: 11.8 to 0.37 for a record's key | applyWrites of 200: 5,635 to 2,735; createRecord 231 to 210 | server |
| A refresh looks at 4 other sessions and not at 200 | refreshSession 552 to 164 with many sessions | server |
| Salsa20 on vectors in scrypt | createSession 32,251 to 21,097 | password |
| An export's nodes that are within 8 KB are read together | getRepo of commits of 200: 0.8 times, in pairs | store |

And left then:

- **Several events in one call.** Those that are there together go together already: up to 15 in one `writev`, and 9 on average with 16 clients that write and 100 consumers. An event that comes alone goes out at once, one call for each consumer, and nothing waits for more to come. A C program that does
  nothing but this `writev` to 100 sockets by turns takes 5.7 to 8.5 us for each at best, so there the kernel is the floor.
- **Fewer allocations.** A createRecord makes some 260. Rattle's heap takes 6 to 9 us for them, so with half of them gone a write would be 2% cheaper.
- **scrypt's xor with the old block and the mixing in one pass**, so that the CPU could calculate while it waits for memory: nothing.

**createSession can't get to 4 times less than the reference**: with the same scrypt parameters the hash alone costs half of what the reference pays for all of it, and weaker parameters aren't worth it. An upload can't either, with ordinary instructions for SHA-256.

## Again

```bash
# needs cocoon's conformance harness, which isn't published yet (WORKING.md)
REFERENCE_TOO=1 tools/perf/several.sh OUT.json now=OURS cocoon=COCOON -- -rounds 10    # about 25 minutes. Any number of builds of ours may stand there
tools/perf/table.py OUT.json                                 # --trend shows each round
tools/perf/several.sh OUT.json before=ONE after=OTHER -- -rounds 10 -only "createRecord;getRecord"    # for a change that should make something cheaper
tools/perf/compare.py OUT.json
tools/perf/steps.sh FOLDER OURS "getRecord;getSession"       # instructions, one by one: a difference of 1% shows, whatever the machine does
tools/perf/steps.py FOLDER getRecord --tree server::read::get_record
WATCH=1 SERVER=OTHER tools/perf/run.sh rattle OURS           # samples of where the time goes, the kernel's too
tools/perf/several.sh NONE now=OURS -- -small -connections 1000,10000 -fill 1000000    # KEEP=1, and then start.py with the folder of its state
```

For many clients on many cores: `SERVER=OURS OURS_ENV=DIAMONDBACK_LOOPS=8 tools/perf/run.sh start`, and then `tools/perf/run.sh measure -skip reference -spread 16,64 -cores 0-3,24-27`.

`stops.c`, which takes the samples, stops whichever thread answers first. On a machine as busy as this one that isn't always the one that ran, if two of ours want to: so its shares hold for a client that asks alone, and not for sixteen at once.
