# The rig: everything as one program, under rustc

`build.py` compiles all crates from their `.rt` files with rustc, as separate crates that depend on each other as they really do, and the program
`diamondback` with them. So crates that don't fit together show it without the Rattle compiler, and the conformance harness has a server to talk to.
That harness isn't published yet (conformance/README.md), and `conform.py` and `round.sh` need it. All others here go without.

```sh
tools/rig/build.py                               # this checkout
tools/rig/build.py test -p rig_tests             # the tests of the store, on its model
tools/rig/conform.py run NAME M1                 # compare that build with the reference PDS, and say which scenarios pass
tools/rig/conform.py run NAME-cold --store cold=0.2,conflict=0.05 --against NAME M1   # again with a store that is often cold: nothing may change
RIG=.. tools/rig/conform.py run NAME-real --against NAME M1   # again with a build of `--real store`, in a folder of its own: nothing may change
tools/rig/conform.py stop                        # `run` leaves the pair up
tools/rig/visitors.py                            # whom that build takes a visitor for, with the header of a proxy and without
RIG=.. tools/rig/ends.py term                    # what clients see of a SIGTERM, a failed sync, a full disk, a disk that it may not ask, or a panic, and what is there after the next start
RIG=.. tools/rig/ends.py log                     # a standard error that is full, gone, closed or that nobody reads, with a SIGTERM or a planted panic at the end
RIG=.. tools/rig/busy.py                         # a day of the busiest honest uses, and how far each is from the first limit that would say no
RIG=.. tools/rig/set_clock.py                    # somebody sets the clock back or forwards: whom a limit still holds, whose revs are from tomorrow, and what the log says
RIG=.. tools/rig/fill.py                         # how much of the disk one account takes in an hour and in a day, if it writes all that the limits allow
RIG=.. tools/rig/ends.py size                    # a file that may not grow any more (`ulimit -f`), for a blob and for the log, with the signal ignored and not
RIG=.. tools/rig/ends.py lives                   # a host that lost its data and begins anew under its name: what consumers hear that still have a cursor from before
RIG=.. tools/rig/ends.py lost                    # events that a disk has damaged, and relays that come back at once whenever their stream ends there: what each hears, before and after the store gives them up, and what it costs meanwhile. Needs `plants.py keeps`, and six minutes
RIG=.. tools/rig/ends.py quota                   # whether an account's blobs stay within DIAMONDBACK_ACCOUNT_BLOBS: 20 uploads at once, kills, and records that go
tools/rig/soak.py --minutes 60                   # mixed load for an hour, with memory, descriptors and threads watched
tools/rig/rows.py                                # how much memory strangers can make it take at once, and with --rows writes,many_writes those with an account
tools/rig/crash.py --torn 0.8 --start-kills 0.7  # kills under load and rows of killed starts, each over a log that ends in a part of a group
tools/rig/crash.py --movers 3 --accounts 12      # the same with accounts that move in again and again, so that kills come between two parts of an import
tools/rig/upgrade.py OLD NEW                     # whether a newer server takes over what an older one has left, and what becomes of it if somebody goes back
tools/rig/halves.py OLD NEW                      # what becomes of accounts whose import an older program, which brought them in parts, didn't end
tools/rig/known.py OLD NEW                       # whether whoever signed in from a network before still goes before strangers after an older one ran
tools/rig/guests.py OLD NEW                      # what becomes of apps that were let in by OAuth, and of their uploads, when an older one ran in between, and when two weeks are over
tools/rig/invites.py OLD NEW                     # whether invite codes for accounts to give to others go on, whichever program made them, and are turned off together
tools/rig/programs.sh COMMIT                     # the server of a commit, with usual and with small limits, for upgrade.py
tools/rig/races.sh                               # this checkout's server with a pause before each batch, and the control for it, for tests of races
tools/rig/box.sh NAME PROGRAM SCRIPT ARGS..      # one of these scripts on a program of Rattle's compiler, in a box: crash.py, ends.py, soak.py
tools/rig/check-all.sh                           # the tests of all crates, on this tree
tools/rig/round.sh NAME EARLIER...               # everything on this commit: check, compare three times, write conformance/RESULTS.md, and with OLD=COMMIT take over an older server's data
```

It prints where each crate's code is from, and where the code, `BUILD.bazel` and the order in docs/ARCHITECTURE.md disagree about who uses whom.

**What a pass means:** the logic is right as far as the test looks, "under rustc with an in-memory store". It says nothing about the contracts, the proofs or whether Rattle takes
the code: `tools/strip.py` lists at its top what rustc doesn't get to see. In one respect it says more than a Rattle build would: overflow and indices are checked here
in all crates, and a plain crate that isn't proved has no checks under Rattle. So a panic here is a bug, and may be corrupt memory there.

## An update

`upgrade.py OLD NEW` says at its top what it does, and conformance/CRASH.md has the results. Take the commit that your server runs as OLD, and the programs with
the usual limits and those with small ones: only with these does the store have checkpoints and accounts' files within minutes.

Planted servers show that it would notice something: `next-format`, `short-lists` and `signs-out` (crash/plants.py). After the last one people would have to sign in again, and that is a fault. That some have to refresh
their session isn't: it says how many. **One control is missing:** a real old program whose data really don't open any more. `next-format` stands for that case.

## What stands in for what

| Stand-in | What it is for |
|---|---|
| `backup/`: nothing. A server with the model of the store has no backups | crates/backup, where the store is a model |
| `store/`: everything in memory, lost at the end. Refuses to run without `DIAMONDBACK_MODEL_STORE=memory` | the model that crates/store is compared with. `--real store` takes crates/store |
| `linux_shim/`: Rattle's `std::os::linux` and `read_vectored_with`, put together from tools/net/shim and crates/store/tools/shim, and its `std::signal` | everything under rustc |

## The model of the store

`DIAMONDBACK_MODEL_STORE=memory,cold=0.2,conflict=0.05,seed=7,sync_ms=2` makes a fifth of the reads `Cold` and one submit in 20 a `Conflict`, at random. Handlers
have to survive both without a client noticing. The model says on stderr how often each has happened. The switches are described in `store/src/lib.rs`.

`tests/tests/store.rs` has a test for each promise of docs/INTERFACES.md and for each point of crates/store/DESIGN.md, "Where INTERFACES.md leaves a choice". They run against
any store: `build.py --real store test -p rig_tests`. `tests/tests/model.rs` is about the model alone. Of 17 bugs that were planted in the model, `store.rs` caught 16, and the
17th makes no difference to a caller.
