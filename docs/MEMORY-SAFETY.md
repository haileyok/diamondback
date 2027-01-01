# What is proved about memory, and what that rests on

Rattle's compiler gives a program a verdict if its proof checker has accepted a proof about the very bytes of the file. `tools/rattle/build-proved` makes such a program of this server from nothing, and the same commit gives the same bytes each
time. **For a server that runs any other file, nothing here applies.** That goes for rustc's build and for `compile.py --checked` too: they check bounds and overflow at run time, and no proof speaks of them.

These programs got the verdict, `proved` and without any axiom, each made from nothing. "In one run" is what `tools/rattle/try-proved` said of the file, which has some 40 tests of the whole server.
Commits named here are from before this repository's history begins, but for the last ten rows. The last one is of the sources in `crates/*/src` as they are here. **Whoever changes those has to make a new row** (`tools/rattle/build-proved`), or say here that there is none yet.

| Commit | SHA-256 | Verdict | In one run |
|---|---|---|---|
| 7ba6a082 | 071b8f7a62d2c9f547d21504037a2e00b37b04ec0682227e8cf76af6a0b5d7de | twice, in two checkouts, with the same file to the last byte | |
| 6019db7a | bc3c69e1a29d32ff591f46afcefc373e5ee18fab117fe31115acb930b3becbe3 | once | |
| 5ec051d6 | d0e3b324f6e8d2ccd3f2545c92785687d37efe1119279b335caa97eccf037b76 | once | |
| b131837c | 3a7652e7dbe14c9a732e2b7e51718fc480c05014a20b9a5534316cc1c87c4dc4 | once | all but `upgrade` passed |
| edca0d6a | a2e18ba595847ff17f777e61279d25ec456aac984dafd128a0c44c1f09817aca | once | all passed |
| 9fda1928 | 16accf20c0097b7c914a42dc412fa7e423310fcb778101446bec4b7d9737c28c | once | all but `calls` passed. That was a mistake of the script |
| f657e607 | 0f5c9679a99ba67f80fe8a6214c4854e36093027bfd05863be304c612cb3dc45 | twice, with the same file | **not to be served:** after a kill the store refused writes until the log's next file was there, and two of three `move.py` failed by it. That is mended in the next one |
| b8da2a8c | 148891fe7a09e609fba3164cd8e7977fc8e7623252ece448cb4b1beb03a1b41a | twice, with the same file to the last byte | all passed |
| 6866e18d | a9bf0e97bead4de32d4cf3312fc247b9a5098911eead0855ae6bf6e6b189e3d1 | twice, with the same file to the last byte | all passed, `twins` in a second run: in the first, one of 12,202 conversations showed a race that rustc's build has too ([STATUS.md](STATUS.md), "Known faults and limits") |
| the sources of 2026-12-22, 17:55 UTC, "Repositories of any size, .." | 86c995663fa4e431e185d10dca830dfa2235aa6cc4ff5e53b70770328ce560d4 | twice, with the same file to the last byte | `life.py`, `move.py`, `dids.py`, `large_blobs.py`, `pieces.py` and `pull.py` passed. **Not to be served with `DIAMONDBACK_BLOB_LIMIT` far above 8 MB:** small packed uploads could fill the memory. That is mended in the next one |
| the sources of 2026-12-22, 18:43 UTC, "uploadBlob: what comes packed is unpacked no further than 8 MiB" | e64aa2c1e229e2171f945e63ea9bc5cec4b82448edb16ec6b7002b2ef7aaa8d4 | once | all passed: the three with an app's own library in a second run, since that was missing in the first, and the fuzzer's one complaint was a mistake of its own, which is mended. `deploy/`'s checks haven't been run with it |
| the sources of 2026-12-23, 01:10 UTC, "Many clients use all cores, .." | d2b57b1047b24237b5eb0d79e897207a06d41eaf0fd8b9f1a391c08a3c40c7c8 | once | `life.py`, `move.py`, `dids.py`, `large_blobs.py`, `pieces.py` and `pull.py` passed |
| the sources of 2026-12-23, 02:35 UTC, "Backups that go on, .." | 2cbca3d472eb2fb70713ba8bb9d520831d1a8d616d3db5916f8cd4ea4c721016 | once | all passed, and so did all of `deploy/check-all`, some lines of it only after two of its scripts were mended |
| the sources of 2026-12-23, 09:44 UTC, "Backups that always fit .." | 2e958249f07da971ee3ddf6d447c187a81643495ca188c9b1ea9e6f9cb82202b | once | all passed |
| the sources of 2026-12-23, 12:56 UTC, "Docker Compose behind a Cloudflare tunnel, .." | e0008c140565d13dab882aff7c5131fe2aa13cdaf3d5e7068269bf8491d72207 | once | all passed. `deploy/`'s checks haven't been run with it |
| the sources of 2026-12-24, 03:37 UTC, "YubiKeys, restores that say what is missing, .." | 75829008ebc7c3904d5b6ded85d5951b23e7a64993b7b9415c815153c90173d4 | twice, with the same file to the last byte | all passed, `appview.py` in a second run: in the first it signed a token of its own with an epoch as they were before, which the server is right to refuse, and that is mended in the script. `deploy/`'s checks haven't been run with it as a whole |
| the sources of 2026-12-24, 18:13 UTC, "Accounts for automated agents, .." | 5ca78a0a72674c1c373dd44a8012aad5c6be8f7a002d9d8ea2a28f30bdbdb5f8 | once | all passed. `deploy/`'s checks haven't been run with it |
| the sources of 2026-12-25, 02:59 UTC, "Relays that have lost the server .." | c2a6994a09181c1310edc4b202c74bcaf3840d2ac1bd4f45a146199a5dcf22b3 | once | all passed. `deploy/`'s checks haven't been run with it |
| this one | 24d78b63ec85721f310b886a58e8db319e574c6283280e6b5e98dbbaa2158e4e | twice, with the same file to the last byte | **not run yet.** Of its tests `crash.py` passed with 6 rounds, and `term`, `log`, `size`, `lives` and `quota` of `ends.py`. `deploy/`'s checks haven't been run with it either |

The sentence below may be used of a server only when the file that it runs is one of those, and when it runs in the container of `deploy/`, or in another place that keeps to the table under "What it assumes of the machine and of the start".
[DOCKER.md](DOCKER.md#what-of-the-proof-is-true-here) says how the compose project stands to that table.

## The sentence

> For the program that we serve there is a machine-checked proof, down to its machine code, that nothing anybody sends it can make it read or write memory that isn't its own.

It doesn't say that the answers are right, or that the program never stops. Use those two with it, always.

It holds for one file, whose SHA-256 `tools/rattle/build-proved` writes beside it. It says nothing about a build by rustc, or by `compile.py`, with `--checked` or without.

## What the theorem states

Rattle's compiler gives an executable with a verdict only when its proof checker, AnTT, has accepted a proof of this, where `crates` is the intermediate code (MIR) of all of our crates and Rattle's:

    IsVerified x86_64 limits linux_calls linux_loader crates main main-guarantee        rattle/logic/guarantees/src/Verified.antt

It says that for any input that Linux can give the process at its start, any answers of its system calls and any order of its threads, no run of `main` ends as `faulted`. Rattle's words for that outcome are
"undefined behavior, so compiled code may do anything" (`rattle/logic/semantics/machine/src/Machine.antt`): a read or write through a pointer to where it may not reach, a value that its type doesn't allow, a
data race. The compiler's own theorem, `IsBuiltFrom` (`rattle/compiler/backend/codegen/specs/Program.antt`), carries it over to the bytes of the file: no state that the process can reach on the model of x86-64 and
Linux has `crashed`.

`main-guarantee` is what our `main` promises besides that. It's as little as there can be, and `crates/diamondback/proofs/Safety.antt` has AnTT check these words in every run:

    always = AnyIo             nothing is claimed of the system calls that it makes
    ensures = λ _ _. Unit      nor of the status that it ends with
    may_panic = true
    total = none               it may go on for ever
    detaches = true            and leave threads behind
    limit = none               nothing is said of what it may do

**The bounds of the heap's blocks** aren't in that last statement. In MIR the heap is ordinary memory that Rattle's library deals out. That nothing goes past the end of a block, or uses one after it was given
back, or gives one back twice, is what the contracts of `core`, `alloc`, `heap`, `global` and `std` say. Those are proved, and every call that our program makes keeps them, or there would be no theorem. But
that they say the right thing is for people to read, and Rattle's threat model counts them among what is trusted.

So this is what the theorem allows a run to do:

- **It may stop.** A wrong index, an overflow, a failed `unwrap` or a full stack ends the whole process, at once and for everybody. That's a way to refuse service, and no proof here rules it out.
- **It may use up the machine's memory,** never end, or tell something by how long it takes.
- **It may give a wrong answer,** even one with something in it that this visitor shouldn't see: that would be a mistake in our logic with memory that is ours. The tests, the attacks and the reviews
  are what we have against that, and the contracts of the crates in `tools/rattle/proved.txt`. What an earlier request left in our own memory is ours too, so the theorem doesn't say that it stays secret.

## How the program is made

Plain Rattle checks nothing at run time and relies on proofs of our contracts, and most of those are still to be written. So the program is built from a copy (`tools/rattle/checked.py`):

- **A crate in `tools/rattle/proved.txt` goes in whole,** with its contracts and its proofs. It has no checks at run time, since its proof stands in for them. All crates below it have to be there too.
  Only `encoding` is on that list. Others are proved with their contracts as well, but keep their checks, for the reason below.
- **Every other crate of ours goes in with checks at run time:** each module is in Rattle's Rust dialect, in which a wrong index or an overflow panics. Our contracts are taken out, and with them the
  duty to prove them. The state that only proofs look at goes too: in the place of `Element` from `std::algebra`, which takes no room and does nothing, stands one of which nobody asks for a proof, and all
  values behind a `KeyedMutex` have the same key (`OWED` and `NO_GHOSTS` in `checked.py`). The lock itself is Rattle's. What stays to be proved is that nothing undefined happens. The library's own tactic does that, but for two short proofs, in `proofs/Safety.antt` of `store` and `say`.
- **Rattle's library, and its zlib crates, go in as they are.** They check nothing for their callers. What they require of a caller is proved at each call, and where that didn't follow by itself, the
  source now checks it at run time, in `gzip`, `http` and `server`.

All of these crates' theorems are linked into one, checked as a whole, and the code comes from what was proved.

**What is served is the file of `tools/rattle/build-proved` and no other, unchanged to the last byte,** and `tools/rattle/try-proved FOLDER OUT` has to have said `all passed` of that very hash. It runs M1, M2, `crash.py`,
`upgrade.py`, `life.py`, `move.py`, `twins.py` and the rest, from the commit that the program was made from, and its head says what isn't in it. Given `/bin/false` for the program, all 29 of its tests that are about the program failed. The theorem is about these bytes. The file of `compile.py --checked` is another one, of which no theorem speaks: it's good for a quick test of the sources and may not be served. It takes `proved.txt` at its word, and nobody
proves there that the callers of those crates keep to what the proofs ask for. So it refuses to begin if anything in them that another crate can reach asks for something, by a `requires` for example.

Why the two aren't the same, though source, compiler and checks at run time are: a verdict takes the MIR of the whole program at once and compiles only what `main` reaches, while `compile.py` compiles one
crate after the other, each with all that it has. In one comparison the verdict's file had 5,620 functions and the other one 6,873, 5,420 of them by the same name in both.

**Why the proved crates keep their checks.** `hash`, `syntax`, `cbor`, `http_wire`, `json` and `lexicon` have been on the list too. That program had its verdict (24068289, SHA-256
5b58bffe8a2b6f5fc233d898b4bb134390dc44562ac362921b4c8ad3df7cb809) and passed M1, M2, `crash.py` and `twins.py`. But it was no faster than the same source with `encoding` alone. CPU time for each request,
in two runs of 30 rounds with the two in swapped places (`tools/perf`, one core, load 34 to 94). "Times" has a 95% interval:

| | `encoding` alone | the seven | times |
|---|---|---|---|
| createRecord, a usual post | 206 us | 213 us | 1.03 (0.99 to 1.07) |
| createRecord, 60 KB of JSON | 1,425 us | 1,429 us | 0.98 (0.96 to 1.05) |
| getRecord | 32.1 us | 31.9 us | 1.00 (0.98 to 1.05) |
| getRecord, 60 KB | 180 us | 181 us | 1.00 (0.99 to 1.02) |
| listRecords of 100 | 139 us | 139 us | 0.99 (0.97 to 1.03) |
| applyWrites of 200 | 2,203 us | 2,177 us | 0.99 (0.96 to 1.02) |
| getRepo of 10,000 records | 11.1 ms | 11.3 ms | 1.02 (1.01 to 1.04) |
| createSession | 21.3 ms | 21.0 ms | 1.01 (0.94 to 1.11) |

A file against itself gave medians from 1.00 to 1.03, so this can't show a gain of 1 or 2%. The theorem says the same of both files. But AnTT and the prover are new, and a check at run time doesn't depend on them. So without
a gain the checks stay, above all in the crates that read a stranger's bytes first.

## What it rests on

If one of these is wrong, the sentence can be false:

- **AnTT, which checks the proofs, and Rattle's compiler,** in this order of weight: AnTT's kernel and elaborator, the part of the compiler that turns source into MIR, the definitions of what MIR means
  and of what the theorems state, and the program `rattle` itself, which was built by its bootstrap and is not itself proved. Its makers say that both are new, and that no person has read AnTT's kernel
  line by line.
- **The contracts of Rattle's library.** For the heap they are what says that an access is inside of its block. They are proved of the library's code, along with our program.
- **The models of the processor and of Linux.** They were tested against real ones and aren't proved, and their makers know of rare runs that they miss: of such a run the theorem says nothing. The
  processor's covers AMD's from Zen and Intel's from Haswell, and was tested on server parts only. The one that we tried it on is a Threadripper 7960X, which is Zen 4 but no server part. A virtual
  machine with a key of its own (SEV, TDX) isn't covered. The model of Linux is for 6.18. **We tried it on 7.0,** and read the difference only in part (the next section says which).
- **What a program can do to itself through files.** Who opens `/proc/self/mem` can write anywhere, and no proof sees that. The same goes for most devices. The server names no such file. It opens
  files only in its data folder, under names that it makes itself, and those that its configuration names, so whoever runs it mustn't put a link to a special file there. At its start it opens
  `/dev/null` for each of the descriptors 0 to 2 that is closed, and its own standard error once more under `/proc/self/fd` if that is a pipe. The model of Linux covers both.
- **Our scripts stand in Bazel's place.** Rattle's own build runs these steps under Bazel, and we run them from `tools/rattle/`. The compiler takes the logic that was checked before from AnTT's caches, and
  whether those belong to the source of now is for our scripts to say. So only a run from nothing counts (`--fresh`, with an empty `PROVING` and an empty `ANTT_CACHE_DIR`).
- **The machine, and how the program is started,** which the next section has in full.

`rattle/docs/THREAT_MODEL.md`, `rattle/docs/THREAT_MODEL_DETAILS.md`, `rattle/compiler/backend/refinement/DETAILS.md` and `x86-model/x86-user/docs/CLAIM.md` in Rattle's repository have the full lists.

## What it assumes of the machine and of the start

The theorem about the file holds for a process whose machine and start are as `IsHost` and `outside` say, in Rattle's `rattle/compiler/backend/refinement/linux/specs/Executable.antt`, and for the
model's own conditions (`CLAIM.md`, there U1 to U13 and L1 to L21). This is all that those two ask for, with how it stood where we tried it, on a Threadripper 7960X with Ubuntu's kernel 7.0 and Docker 29.10.1 without
root, in the container that `deploy/common.sh` starts. "The box" is a container of the same kind in which small programs looked around. **Yes** was looked at or tried, **trust** can't be.
**On another machine you have to look yourself.**

| What is assumed | Is it so? | How we know |
|---|---|---|
| The processor and its settings are ones that the model covers (`evidence`, `is_modeled`) | trust | It is Zen 4 (family 25, model 24), on bare metal. The model has Zen 4, tested on other parts |
| It has SSE3 to SSE4.2, POPCNT, LZCNT, BMI1, BMI2, AVX, AVX2 and FMA, and Linux has AVX on (`has_features`, `enables_avx`) | yes | `/proc/cpuinfo` has all eleven. XCR0 is 0x2e7 in the box. AVX-512 counts only for a program made with `--processor`, and ours isn't |
| The kernel does as Linux 6.18 means to, and no bug of it or of the processor shows | **trust** | It was Ubuntu's 7.0.0-48. Its source was compared with that of 6.18.66, see below: no difference was found that one of our calls would show, and not all of it was read. What the model asks of how the kernel was built and booted is so (`/boot/config` and `/proc/cmdline`) |
| `SIGPIPE` isn't blocked at the start (`lets_sigpipe_in`) | yes | Nothing is blocked or ignored at the start, in the box |
| The clock can be read without a call: RDTSC is on, and the kernel's own code for it takes less than 4 KB of stack (`lists_clock`) | yes | RDTSC ran in the box, and the filter lets nobody turn it off. None of that code's functions takes more than 48 bytes and a few registers |
| No filter refuses a call that the program can reach (`is_unfiltered`) | yes | Below |
| A call may give any answer, but the only signal that it may raise is `SIGPIPE` | yes, as `confine` ignores `SIGXFSZ`, which the limit for one file would raise | Below. `deploy/check-walls` asks it of the server that runs |
| Nobody sends a signal whose default is a core dump, or that a fault could raise. Others may come at any time, `SIGKILL` too | yes | Only `confine` can: it sends `SIGTERM`, `SIGINT` and `SIGKILL`. The memory limit sends `SIGKILL`. There is no limit on CPU time, which would send `SIGXCPU`, and no real-time policy |
| The process isn't process 1 | yes | `confine` is |
| No open file is the process's own memory, a device, or in `/proc` or `/sys` other than to read | yes | Landlock refuses `/proc/self/mem` and every device, for reading and for writing. In `/data`, `mknod` and `symlink` are refused, by the filter. All tried in the box |
| Descriptors 0, 1 and 2 are open, and no other is anything special | yes | `/dev/null` and two pipes, and nothing else. `main` opens the three itself if they aren't there |
| Nobody changes the file while it runs | yes | The root is read-only, and Landlock lets the program only read and execute its own file |
| There is room for the file's tables, and nobody lowers the limit on the stack | yes | It starts. 4 GB of memory, 8 MB of stack, no limit on addresses or data |
| No debugger, no probe in the process, and no profiler that uses the processor's precise sampling | yes, **as long as nobody does it** | `TracerPid` is 0. Whoever looks at the live server with `gdb`, `perf`, `bpftrace` or the like suspends the theorem for as long as that takes |
| If the process is frozen and thawed, no call that starts again has other arguments than before | yes | None of our scripts pauses a container |
| Memory, disks and devices of the machine do what they should | trust | |

What it assumes only for a promise that the program ends (that no thread starves, that waits run out) doesn't matter here, as we promise nothing of the kind.

**Limits and Landlock are ordinary errors.** What Landlock refuses, or the limits on processes, descriptors and memory, comes back as the error of a call, and the theorem allows any answer. Three calls can't
fail in the model (`sysinfo`, `getrlimit`, `clock_gettime`), and none of these walls touches them. `no-new-privileges` changes nothing but `execve`, which the program can't make. If the container runs out of
memory, Linux kills the process, and that's allowed at any time.

**The filters.** The assumption is about arguments, and not only about calls: for each call that some run of the program can reach, everything that `is_usual_use` lets it pass has to go through, not even
refused as an ordinary error. Two filters lie over the server, Docker's and ours (`deploy/confine/filter.go`).

- `tools/rattle/check-calls.py PROGRAM` takes the calls from the program itself, since a verdict links a wrapper only for those that `main` can reach. There are 66 in the last six programs, and 64 in the three before them. It compares them with our filter, and for the five where that looks at arguments (`mmap`, `clone`, `ioctl`, `socket`, `prlimit64`) the arguments too.
  The theorem asks for `prlimit64` only where it sets nothing (`reads_own_limit`), and our filter lets just that through. It says `allowed calls=66 refused=0`.
  **With a filter that refuses one of these calls the sentence isn't true of the server.** An early one of ours refused `dup2`, `getcwd`, `readlink` and `sysinfo`.
- `tools/rattle/try-calls.c` makes the same calls behind both filters. With Docker's own and ours all go through.
- For `socket` the words of the assumption ask for more than we allow: unix sockets, IPv6 and UDP too. Our filter lets only TCP over IPv4 through. That's enough, as a filter only has to be described truly for calls
  that the process really makes (`CLAIM.md`, L14), and ours makes no others unless its settings name an IPv6 address. By the same paragraph a call to the outside may be refused with `EPERM`, so of those four it is
  `sysinfo`, which the model says can't fail, that broke the assumption beyond doubt. We don't build on that finer reading, and allow all four.

**The limit for one file** (`--ulimit fsize`) has Linux send `SIGXFSZ` to whoever writes past it, which ends the process. The theorem says nothing of a run after that. That's why `confine` ignores the signal before it
starts the program: the write then fails with `EFBIG`, an ordinary error, and the assumption holds, as a signal that Linux drops at once doesn't count. What the server makes of that error was tried
on a verdict's program, with small limits set while it ran, a kill, and a start without them. Everything that was answered with a 200 was there each time:

| What goes past the limit | With the signal ignored | Without that |
|---|---|---|
| A blob | that upload gets a 503, and the server goes on | ended by the signal |
| The log, in the middle of its file | the server ends by itself with status 1, "the store is closed", and nobody gets an answer for what wasn't written | ended by the signal |
| The log's next file, which is made ahead in one piece | records get a 503 once this file is full, small ones go on for a while | ended by the signal |

The log's files have 64 MB and a blob a few, so nothing of that comes near the 8 GB of `deploy/settings.example`.

**The kernel's version.** The model is of 6.18, and we tried the program on Ubuntu's 7.0.0-48, which is 7.0.14 with patches. The source of another build of that kernel, 7.0.0-44 (Ubuntu's `linux-source-7.0.0`), was compared with that of
6.18.66, for the calls of the programs up to 6866e18d. **`linkat`, `ftruncate` and the two time limits of `setsockopt` came since, and haven't been compared.**

- The function that a call enters is the same, word for word, for 58. For the other five (`mkdir`, `poll`, `renameat2`, `statx`, `unlinkat`) only the way it holds on to a path or a time has changed.
  Below `nanosleep` only the names of three helpers differ, and what it writes, the time that is left, is the same.
- The places where the kernel writes into a process's memory were listed for both, in the folders that these calls are in, 1,077 the same. No other one can be reached by our calls: they belong to
  `F_GETDELEG`, `getsockname`, passed descriptors, `rseq`, which the program never registers, and to things that it doesn't use at all.
- For two calls, `getsockopt` with `TCP_INFO` and `prlimit64`, 6.18.66 was laid beside 7.0.14 as kernel.org has it, without Ubuntu's patches. What writes into the process is the same: 280 bytes at
  the most, where we ask for 512, and 16.
- What builds the frame for a signal, the entry of a call, `ioctl` and the kernel's own code for `getrandom` are the same. In that for the clock, only `gettimeofday` and a hint to the compiler differ.
- In what lies beneath, some 6,100 lines differ in 42 files. About 2,700 of them, 36 files, were read: memory maps, `clone`, signals, `futex`, epoll, descriptors, sockets and TCP. They change locks, names and accounting, and
  how many maps a process may have before `mremap` says `ENOMEM`. **Not read** were the lookup of paths, locks on files, page faults and the page cache, nor were the file systems, the rest of the network and the
  scheduler compared at all. That would take days, and it wouldn't be a proof either.

Between 7.0.0-44 and 7.0.0-48, by Ubuntu's sources of both, the 1,208 places where the kernel writes into a process's memory, in the same folders as above, are the same. So are what a
call enters (`arch/x86/entry`), signals, `futex`, epoll, `net/socket.c`, `fs/open.c`, `fs/file.c`, `mm/mmap.c`, the kernel's own code for the clock and `getrandom`. In what lies beneath, 435 lines in 32 files have changed, and
were read: `mremap`, `mprotect`, `madvise`, page faults and large pages, the lookup of paths, `statx`, TCP, the clock and Landlock. Most give a function for `userfaultfd`, which we don't use, another name. The others are repairs in what
the kernel counts and holds on to for itself. No difference was found that one of our calls would show. The file systems (140 lines of ext4's among them), the scheduler and cgroups weren't read.

Whether 7.0.0-48 has every repair of 6.18.66 wasn't looked at.

## What people have to read

**Four `unsafe` blocks promise something that no proof looks at,** since Rattle's std says only in words what they need. A comment at each says why it is so:

- `from_raw_fd` in `crates/http/src/sys.rt` (twice) and `crates/store/src/linux.rt` turns a number that Linux has just returned into an owned descriptor. The descriptor has to be ours.
- `dup2` in `crates/say/src/lib.rt` puts the same pipe in the place of standard error. No file that anything else owns may be in that place.

If one of these were wrong, we'd close or use somebody else's file or socket. That's bad enough, but it isn't an access to memory. `safety.py` lists every such block, so that a new one can't come in
unseen. **The verdict doesn't notice such a mistake:** with the number halved in `store`'s `from_raw_fd`, or 7 in the place of standard error for `dup2`, it still says `proved` (tried, below).

## What was planted, and what refused it

A check that never says no is worth nothing. `tools/rattle/test-verdict.py` starts from a finished run, changes one place in the source, and runs `verdict.py` again without `--fresh`, so each of these would also
show that something old was taken for new. It ran on the programs of edca0d6a, b8da2a8c and 6866e18d, each time with the same answers:

| Planted | What the verdict said |
|---|---|
| Reads `bytes[bytes.len()]`, in `encoding`, which has no checks at run time | refused at that line, by the goal `len < length bytes`, which is false |
| Calls a function with a `width` that breaks its `requires` | refused at the call: `length symbols ≡ 2 ^ width` with `width = 6` and 16 symbols |
| A `requires` that asks for one symbol too few | refused inside, where the symbol is taken: `waiting / 2 ^ held < length symbols` doesn't follow any more |
| `get_unchecked(line.len())` in an `unsafe` of `say` | refused at that line: the index has to fit |
| The same byte through a raw pointer | refused, as no rule covers a raw pointer at all. So this says nothing about the byte, only that such a line can't come in without a proof |
| `say`'s own short proof taken away | refused: the question for `poll` that it answers is open |
| `gzip`'s check before a read of eight bytes in zlib's crates taken away | refused at the read: `at + 8 ≤ length data` doesn't follow |
| One letter in a file that `lexicon` takes in with `include_str!` | `proved`, and the new program has the new letter |
| A wrong descriptor for `from_raw_fd`, and one for `dup2` | **`proved`, both.** See above |
| Nothing | `proved`, and the same file to the last byte, in another folder |

An index past the end in one of the other crates isn't in the list, as there it isn't a fault of this kind: it stops the program.

## How to check it

```bash
tools/rattle/build-proved COMMIT FOLDER     # the program of a commit from nothing, and what it was made from beside it. 18 minutes, 8.3 GB. Only this counts
cd FOLDER && head -1 diamondback.made-from | sha256sum -c      # whether a file is still the one that was proved
tools/rattle/check-calls.py FOLDER/diamondback                 # whether our filter lets through all that the theorem needs. tools/rattle/try-calls.c tries it behind Docker's too

tools/rattle/safety.py all                  # a trial: what is left to prove, by kind and place. 8 minutes, or less for one crate, so for each change
tools/rattle/verdict.py --out FOLDER        # the same steps as build-proved, but only for what has changed since the last time
tools/rattle/verdict.py --contracts         # its first steps only, two minutes or less, for each merge: whether the compiler takes the copy at all. It proves nothing
tools/rattle/test-safety.py                 # plants what isn't safe, and has safety.py find it
tools/rattle/test-verdict.py FOLDER/made    # plants faults after a run of build-proved with KEEP=yes, and has verdict.py refuse them without --fresh
```

**Nobody may strip the file** or take anything out of it: that would be another one. It doesn't need it either. The program names its sources without any folder of the machine that made it
(`crates/server/src/did.rt`), and so it's also the same wherever it is made.

After a change to a crate `safety.py CRATE` has to end in `verdict: trial` or `safe`. If a goal is left, the answer is nearly always a check at run time, with a word on why it can't fail. If a proof
is needed, and it needs no contract of ours, it goes into the crate's `proofs/Safety.antt`.
