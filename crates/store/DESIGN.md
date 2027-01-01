# The store

Status: built and tested; what is proved is under "What is proved, and what is tested". What is measured says so, with "measured". Everything else is calculated or simulated, and says that.
Measurements ran at low priority on the shared cores of a busy machine (ext4 on an NVMe SSD), so they are pessimistic about time.

## In one page

- Everything that happens is a **batch** in one append-only **log**. All batches that wait are written as one **group** and synced by one
  `fdatasync`. A group is there after a crash entirely or not at all, and so is each batch in it.
- An account's older data are in one or two files of its own: the **base** (its repo) and the **top** (its private rows, and what the repo has
  gained and lost since the base). Both hold their own index, sorted by key and by digest. A **housekeeper** thread writes them.
- **A whole repository of any size** can come at once. It is written straight into a new base and top, and one batch makes these the account's. See "A repository that comes as a whole".
- Memory holds about 200 bytes per account, and an index of what is in the log but in no file yet: the **tail**. The tail has a limit.
- A **checkpoint** is that memory written to a file. Opening the store reads the newest one and replays the log after it.
- Files are never changed after they are finished. Only the end of the log is written to. So a reader that holds a file open keeps
  its view, a backup is a copy, and a crash can hurt only what was being written.
- **Whatever a read takes from a file is checked against a keyed sum**, which stands elsewhere and was checked itself. Damage gives an error, and a
  line for the owner, but no other answer. See "Damage".

```
store/LOCK
store/log/0000000100000000.log         a segment, named by its first position
store/log/next                         the next one, already full of zeros
store/log/spare                        as large as a segment: the room that a start needs on a full disk
store/log/again                        a file of the log that a start writes, until it is whole
store/log/mark                         how far the log was surely synced: a lower bound, and whether it ends there
store/index/00000001a2b4e000.index     a checkpoint, named by the position from which to replay
store/accounts/2a/0000002a-00000001a2b4d1c8.base     account 42's base as of that position
store/accounts/2a/0000002a-00000001a2f00c10.top      its top, which continues that base
store/accounts/2a/0000002a-0000000000000007.aside    what is sorted while a large one is written. It has this name for a moment only
```

## What cocoon learned, and what this does with it

| Measured there | Here |
|---|---|
| Writing pages is 28% of a create's CPU, SQL 43% | A create is encoded once and appended. No page is ever updated |
| A create writes 198 KB through system calls | 8 KB for a lone create, in the log. About 25 KB for what follows (simulated, below) |
| Groups gave FULL 2.1 times the creates | Always on. No timer: a group is whatever came during the last sync |
| With one core the process stands still during a sync | The sync has a thread of its own, and nobody holds a lock during it |
| An account's blocks lie one to a page: 955 MB read for 67 MB | The base is a CAR file with tables behind it. An export reads it from front to back |
| Reads of cold pages under the write lock made others wait | `submit` never reads. What it checks is in memory |
| A backup of 46 GB took 9 to 11 minutes and copies everything | Files never change, so a backup copies those that are new |
| Start in 0.45 s, peak 234 MB at 100,000 accounts | 0.2 to 0.3 s and 44 MB at 10,000 accounts with 10 million records (below) |
| A checkpoint of the WAL made all writers wait, for up to 76 s | Nothing here has to be finished before a commit can go on, until the disk is full |

**What contradicts ARCHITECTURE.md:** an index of all records in memory, as first planned, would have fit the budget of 64 bytes (50 to 60 with
`rev` and by CID) and still been wrong: 1.5 GB at 100,000 accounts, all of it read at each start and written at each checkpoint. That is
settled now. "Nothing is written twice" holds for the log, but not for the store as a whole: live data are copied once from the log into an
account's file, and more often if the account goes on writing. What that costs is below.

## The crash model

What a proof of `recover` rests on. If one of these is false, so is the guarantee.

1. **A successful `fdatasync` means that the bytes written to that file before it are on the disk**, and stay there: the drive doesn't lie about its
   cache, and nothing else writes to our files.
2. **Bytes that were synced and not written since don't change in a crash.** We never write to a sector that holds synced log data: groups
   start and end at multiples of 4,096 bytes. So this needs no promise about a torn sector's neighbours, only about 4 KB pages.
3. **What was written but not synced may be anything**: old, new, a mixture by sector or byte, or garbage. The theorem allows any bytes there.
4. **A torn group doesn't pass its checksum.** This is the one hypothesis of the theorem that bad luck could break. For whatever a user puts into
   a group, and whatever a power cut makes of it, at most `n - 1` of the 2^61 secrets let the change pass, where `n` is the number of 4-byte words. `recover` asks at
   each page of the torn group whether a group starts there, so the odds of a mistake are at most that times the pages: 1 in 2^49 for a group of 8 KB and 1 in 2^25 for one of 32 MB, for each power cut
   that tears a group. One changed word is always noticed. (Behind the torn group are zeros, which are no group whatever the secret is.)
   What a reader sees if it does go wrong: commits that nobody was told are durable, and a piece of one of them, 512 bytes or more, isn't what was written. If the piece is in the
   structure of a batch, the store most likely refuses to open. If it is in a value, a key or an event, that has a sum of its own, so asking for it gives `Failed`.
5. **A successful `fsync` of a directory means that the names made, removed or changed in it before are on the disk.** Before it, any of those
   changes may or may not have happened. `rename` puts the new name there or leaves the old one, and nothing in between.
6. **`fallocate` or written zeros reserve the space.** False on file systems that copy on write (btrfs, ZFS). There a write may fail for lack of
   space, and the store then closes as after any failed write. It loses nothing, but it stops.
7. **After a failed sync nothing is known about what was written since the last good one.** Linux may call those pages clean and forget them.

Damage to synced data (bit rot, a bug, another program) isn't a crash. That theorem says nothing about it. Another one does, for reads: see "Damage".

## The log

### Positions

A position is an offset in one endless string of bytes. An event's position, the firehose's `seq`, is where its payload starts. Positions grow by what is written, so one log never repeats a number that a consumer saw.

They have to stay below 2^53, as JavaScript reads `seq` as a double. While the log grows nothing in the store looks at that, but no log begins where few are left. A store that is made in December 2026 has 8.9 * 10^15 left: 28 years at 10 MB/s without a pause, and 280 at 1 MB/s.

**A new store begins at 2^32, and 4,096 further for each millisecond since the start of 2026** (`segment::first_position`), or at `Options::first_position` if that is higher, for a server that takes over from another. It's for a host that lost its data
and starts anew under its old name. If the second log began where the first one did, a relay's cursor would lie ahead of it. The relay would be refused (`FutureCursor`), and once the log had passed that cursor it would get the events behind it and
never hear of those before: 24 of 29 in a test. By the clock the second log begins behind the first one's end, and the relay gets all of it. `specs/Lives.antt` says what that takes, and it is proved (`BeginsBehind`):

- The first life has written at most 4,096 bytes of log for each millisecond from its start to the second one's, 4.1 MB/s on average. That matters most for a short one. After an import of 2 GB and a wipe, the second must not begin within 8.5 minutes of
  the first one's start. That's why it isn't 1,024 for each millisecond since 1970, which would do until 2248: it would be 34 minutes then.
- The clock is right both times. One from before 2026, or from 2091 on, when fewer than 2^49 positions would be left, can't be. Then the store begins at 2^32 all the same, as every store did before this, and the owner reads in the log what that means.

**`log_start` says where the log began when the store was made, so that the server can tell such a cursor from one that is wrong.** Until the second life has its first event there is no last one, and every cursor but 0 would be beyond it. A relay that is refused doesn't come back by itself:
A relay may give a host up after `FutureCursor`, until somebody requests a crawl. So the server refuses a cursor only if it's beyond the last event and not in front of this place. One in front of it stays, and what it gets begins with the second life's first event, whenever that comes. What the first life had behind that cursor
is gone, and its first word says so (`OutdatedCursor`, crates/server/DESIGN.md). Only a cursor of 0 hears nothing of the kind, as it never had anything. The place is in the first page of each file of the log (`origin`), so it's still known when the first files are gone. An old cursor hears of a gap then, as everybody does who comes from before what was forgotten.

A store that exists goes on as it is. It doesn't matter to an older program where a store begins.

What this doesn't mend:

- a clock that was far ahead in the first life, or is behind in the second, but not before 2026. Nobody notices, and it's as described above;
- **a copy of older data that somebody puts back by hand.** Its log goes on where the copy ends, and gives numbers a second time that consumers have seen with other events. `diamondback restore` jumps ahead of them, see "Backups".

A batch that a crash undoes frees its positions, and they are used again. No consumer ever saw them, as events are given out only when durable.

### Segments

The log is cut into files of 64 MB. A segment's name is its first position, and offset `4096 + position - first` holds that position. The first
4,096 bytes hold a magic number, the version, the store's secret, the first position, that of the segment before it, **the very first position that the store
ever had**, and the time, with a checksum. The last but one is for a store whose checkpoints are all unreadable: the log then has to reach back to the
beginning, or `open` refuses. Otherwise it would come up without the accounts that only a checkpoint knew, and the sweep would take their files for garbage. For the same
reason it refuses if there is no segment, but anything in `index/` or `accounts/` (half a backup, for instance).

The magic number ends with the format's number, "DBL2" now. If a start finds one of ours with another number, a different version of diamondback wrote the data. It says so, with that number, and stops before it has changed any file, so
whoever went back a version knows that nothing is lost. If only that byte is wrong and the rest fits, the header is damaged. A start reads these headers before all other files, so **whoever changes the format of any file has to change this number too**.

`log/next` is made ahead of time and filled with zeros. **Measured, 400 synced writes each, two runs:**

| | 8 KB: CPU, median time | 128 KB |
|---|---|---|
| append to a growing file | 51-53 us, 948-985 us | 95-103 us, 1,106-1,132 us |
| into space from `fallocate` | 41-42, 892-917 | 81-82, 1,121-1,126 |
| over written zeros | **36-38, 288-349** | **58-59, 330-337** |

Overwriting changes no metadata, so the file system's journal has nothing to commit, and the drive is flushed once instead of twice (the cause is
inferred, the times are measured). A third of the time is worth writing the log's bytes twice. The housekeeper writes the zeros, in the background.

It writes them in pieces of 256 KB. The kernel keeps in one piece (a folio) what one call has written, and looks through all of it for each group that is written over a part of it later. So small pieces are good for writes, and large ones for whoever reads much of the log. CPU time in a C program,
ext4, medians of three:

| Filled by | a group of 8 KB, written and synced | 1 MB read, 128 KB at a time |
|---|---|---|
| 1 MB | 23.7 us | 65 to 66 us |
| **256 KB** | 18.7 | 63 to 67 |
| 64 KB | 18.1 | 72 to 77 |
| 16 KB | | 98 to 100 |

Each piece ends at a multiple of 256 KB, though the file's first page has its header. Otherwise the kernel can't keep it whole, and makes several small folios of it.

**Starting one:**

| Step | If it crashes after this step |
|---|---|
| 1. The housekeeper makes `next` as a new file, fills it with zeros and syncs it | `next` is removed at the next start, and never used |
| 2. When the segment before has synced its last group, the sync thread writes the header with the first position into `next`, and syncs | the same |
| 3. Rename `next` to its name | either name; the segment is empty |
| 4. `fsync` the directory | the segment is there and empty |
| 5. Write the first group, `fdatasync` | as for every group |
| 6. Only now acknowledge that group | |

Without step 4 a power cut could lose the name, and with it groups that were synced and acknowledged. Steps 2 to 4 hold up writers once in 64 MB, for about
two syncs.

A new segment starts when the group no longer fits, or when the current one is 6 hours old and not empty. The second rule bounds how long
deleted bytes stay on a server with few writes.

### Groups

```
u32 magic   u32 batches   u64 position   u64 length   u64 sum       32 bytes
batches, then zeros up to a multiple of 4096
```

A group has at most 33 MB, and a header that says more isn't one. `sum` covers the first 24 bytes and all that follows the header, zeros included. Its seed is the store's secret, a random number from the first
start. The position is in the header, so a group that belongs elsewhere is refused. The secret is there because users choose the bytes in a
group and can see positions: without it, a record could contain a forged group at a page boundary, and wait for a crash.

The checksum takes the bytes as 32-bit words and folds `s := (s * secret + w) mod (2^61 - 1)`, from 0. So the text is a polynomial, evaluated at a secret point.
Two different texts of `n` words have the same sum for at most `n - 1` secrets, as their difference is a polynomial with at most that many roots. (That needs 2^61 - 1 to be a prime. It is a known one, a Mersenne prime, and we don't
prove it: `FewSecrets` has it as a hypothesis.) The secret is drawn from 2 to 2^61 - 2. With 0 only the last word would count. **This holds for any two texts, also for those that
somebody chose**, because the secret is the only thing that is random, and nobody outside sees a sum. Taken eight words at a time with one reduction it needs
**1.5 us of CPU for 8 KB, 5.6 GB/s (measured)**, without tables or special instructions.

*The first version was broken*, and the proof found it. It folded `s := mix((s xor w) * K)` with an odd `K` and `mix(x) = x xor (x >> 32)`, starting from the secret. That
notices one changed word, but flip bit 63 of one word and bits 63 and 31 of the next, and the sum stays the same **under every secret** (measured: 2,000 of 2,000 secrets;
the polynomial: none of 2,000). A user could have written a record with a page in which just these words aren't zero, and a power cut that lost the page
would have gone unnoticed. A random `K` doesn't help. CRC-64 has the same weakness against chosen bytes, secret start or not, as it is linear.

**At most one group is being written at any time.** The next is written only after the sync of this one has succeeded. Two things follow from it:
the tail after a crash holds at most one unfinished group, and *a whole group after a broken one proves damage*.

### Torn tail or damage?

`recover` reads groups until one doesn't check. What stands there then is:

| Found | It is | So |
|---|---|---|
| the log is known to have been synced past this place (below) | damage, **also if there are only zeros here** | refuse to open |
| a whole group with its right position at a later page | damage: the later one was written after this one was synced | refuse to open |
| anything else but zeros | a torn group | cut it off |
| zeros | the end | go on |

Refusing names the position. `Options::salvage` (later) would skip the damaged group, whose accounts are then known from the rest of the log.

**Zeros need care**, since a segment is full of them from the start: a synced group that has vanished looks like the end of the log. `recover` is
therefore given a *floor*, the largest position up to which the log is known to have been synced, and ending before it is an error. It comes from:

- the first position of any later segment, as a segment is begun only when the one before is finished and synced;
- the newest checkpoint: the part of it that says where it ends is written only once the log is durable up to there;
- `log/mark`: at most every 10 seconds, if the log has grown or come to rest, the housekeeper writes the durable position there and syncs it: 32 bytes with a counter and a checksum, into two
  slots by turns, 4,096 bytes apart. The higher counter counts. As each write is synced before the next, never more than one slot is in danger, and one can always be read.
  (A write after each group, unsynced, was the first plan. A power cut could have torn both slots, and it would have told nothing more.) A mark can be too low, but never too high.

**The mark also says whether the log is at rest:** all of it is synced, no group waits and nobody is writing one. A clean stop writes that, and so does the housekeeper once nobody has written anything since he last looked. Whatever ends the process then, be it a kill or a power cut,
the next start is as quick as after a clean stop ("Opening after a crash").

**Whoever writes to the log first takes that back** (`MarkFile::soil`): into one slot, then into the other, each synced, whatever they said before. "Whatever", because a process that was killed between the write and the sync leaves a cache that says "not clean", and a disk that says
"clean". The sync thread does it when it has the pen and before it writes its group, and a start before it writes the newest file again. So the first write after a rest costs two syncs more, at most once in 10 seconds, and a start that writes nothing leaves the mark as it is. The housekeeper takes
the mark's lock before he looks whether the pen is there, and the sync thread has the pen before it takes that lock. So no mark can say "at rest" while a group is being written.

**The segments have to fit together** (`recover_all`). For each one but the last, the groups must end *exactly* where the next one begins. Ending before it is
the floor's case. Ending behind it means damage too, or two logs that got mixed up.

**What can still go unnoticed:** the last group or groups were synced and acknowledged, then lost or damaged, and all the evidence for it, a later
group or a newer mark, was lost as well. That takes a drive that lies about syncs, or damage right after a power cut, and at most 10 seconds of writes.
No design closes this entirely, as the evidence for the last sync would need a sync of its own. The tests show it: without a floor and with one
byte changed in the last group, `recover` returns the others.

**A segment is never used again.** A new one is a new file, filled with zeros and synced before it gets its name, so no old group can be in it. Even if
one were, its position and its segment's header would be wrong.

After a cut nothing of the torn group may stay behind, or pieces of it could be mistaken for a part of a later one. See "Opening after a crash".

### A batch

```
u32 length, then parts: u8 kind, fields
  account   u32 number, u16 length, DID
  commit    u32 account, u64 rev, 32 commit digest, 32 MST root digest, u32 changes, u32 blocks
            change: u32 at, u32 length, u64 sum, u16 length, u64 key's sum, key          at 0: deleted
            block:  u32 at, u32 length, u64 sum                  nodes and the commit
  row       u32 owner, u8 is there, u32 length, u16 length, key, u64 sum, value
  deletion  u32 account
  event     u64 time, u32 account, u32 seq_at, u32 length, u64 sum, bytes
  blocks    u32 length, [36 CID, bytes]                          what no event contains
  files     u32 account, u64 top, u64 base, u64 forget           by the housekeeper, and by `load` beside its commit
```

`at` counts from the first byte behind the batch's length. In front of a block's bytes there is always its CID, in the log and in every file, and `sum` is that of both.

A group's sum is checked only at a start, and only from the checkpoint on. So what reads take from the log has sums of its own, 8 bytes each. That of a block or a row's value goes into the map in memory when the
batch is applied, and a replay takes it from the batch's text, whose group was checked. A record's key isn't in the map by digest, only its place, so its sum stands in front of it, and it goes on from the record's
sum: so it fits this record only. An event's sum stands in front of it too, and covers where its position goes, whose 8 bytes count as zeros.

**Blocks are stored once, inside the event.** `submit` looks for the commit's blocks in the events' CAR sections, compares the bytes and keeps only the
place, unless it overlaps the 8 bytes where the position will be. What isn't there goes into a `blocks` part. This halves a create and needs nothing from `repo`.

## Submit

Outside of any lock: check the shape, encode, find the blocks. Then, under the store's lock:

1. Check `expect`, `prev`, new DIDs and numbers. All of it is in memory. `Conflict` if anything fails.
2. The batch gets the next position. Its events get theirs, written into the bytes.
3. Apply it to the index. From here on, reads see it.
4. Queue the bytes, and wake the sync thread if it sleeps.

The sync thread takes all that is queued, puts it into one buffer, computes the sum, writes and syncs, all without a lock. Then it moves the
durable position forward and calls those who wait. A `Ticket` is the batch's end position: it is durable when the durable position has passed it.

`expect` is checked by version. A version is a position: the end of what the view could see. A row is unwritten since then if the tail's newest
entry for it is older. If a new top has taken over the entries that would tell, the answer is `Conflict`, and the caller reads again.

`NotYet` means that the segment has no room and its successor isn't there yet: after a start the housekeeper makes it first of all, and after that whenever the last one was taken. That is 64 MB of zeros and a sync, or twice that
after a kill, when the start has used up the spare one: 0.13 s in the median here, and 1.8 s with a disk that takes half a second for a sync. Nothing has changed then, so whoever submits asks again (`Job::not_written` in the server does, for 5 s).
It also wakes the housekeeper, so nobody asks in vain because he sleeps.

`Full` means that the disk hasn't taken the successor at the last try (`Queue::is_refused`, until one works), or that over 40 MB wait for the disk (more than the largest batch, so that one alone turns nobody away), or that the tail has twice its limit. The last 1 MB
of a segment is kept for batches that only delete, so an account can still be deleted on a full disk, and for `files` batches, which are what frees the log.

## The parts, and what each gives the others

Pure modules are plain Rattle, take and give bytes, and are to be proved. The others do IO or share memory, and are in the Rust dialect. So is the crate's root, since only such a crate may do IO, and each pure module
says `#![dialect(Rattle)]`.

| Module | | |
|---|---|---|
| `types` | pure | what INTERFACES.md names |
| `sum`, `group` | pure | the checksum; a group's bytes, `recover` |
| `walk`, `pen` | pure, but for the writes | going from file to file of the log at a start; who may write at its end |
| `batch` | pure | a batch as bytes, unless something is longer than its field can say, and back as `Part`s |
| `fields` | pure | numbers and bytes one after the other |
| `segment`, `names` | pure | a segment's first page and the mark; what files are called |
| `tail`, `apply` | pure | `Map`: what the log has of one account, by key and by digest; what a commit and a row do to it |
| `shared`, `tails` | pure, but for the locks | a `Map` behind its lock, with an end for the one who writes and one for each who reads (`Own`, `Shown`); all maps of an account, for the index (`Tail`) and for a view (`TailAt`) |
| `events` | pure | `Notes`: 24 bytes for each event that is kept: position, time, account, length. `Feed`: what consumers may see |
| `accounts` | pure | which accounts there are, their numbers, whom a DID leads to; whether a batch may use them as it does; which parts from the log are news to a start |
| `heads` | pure | what each commit of a batch goes on from |
| `node` | pure | one MST node, as far as the store needs it |
| `table` | pure | the bytes of a base or a top: header, pages of keys, pages of digests, and the search in one page |
| `checkpoint` | pure | the index as bytes, and back: an `Outline`, and an `Image` of each account |
| `disk`, `linux` | IO | `Disk` and `DiskFile`, and Linux's |
| `files` | IO | `Writer` and `Table`: a base or a top on a `DiskFile` |
| `spill` | IO | room on the disk for what a large file's writer would otherwise have in memory, and sorting there |
| `load` | IO | a repository that comes as a whole |
| `log` | IO | segments, the queue of groups, writing and syncing one, `read` |
| `kept` | IO | the files that the index names, opened when somebody reads them, and closed when too many are open |
| `index` | IO | what is in memory of each account: its head, its files, its map; checking what a batch expects of that, applying one |
| `recovery` | IO | opening a store; the mark |
| `engine` | IO | `submit`, the sync thread, events, what the housekeeper needs |
| `view`, `export` | IO | `View`, `ViewBlocks`, `Export` |
| `many`, `stream`, `gathered` | IO | several values with few reads; the nodes of a file one after the other; what an export needs of a log in which it stands far apart |
| `rows`, `nodes` | memory only | small rows and nodes that were read or written lately |
| `policy`, `pair`, `checkpoints`, `losses`, `housekeeper` | IO but for the first | one thread: tops and bases, checkpoints, events that can't be read, the next segment, the mark, what is to be removed |
| `ship`, `jump` | IO | what a backup reads of a store that is running; the log of a store that was put back goes on further ahead |
| `options` | | what the owner can choose, and what it is by default |

Everything that touches a file is generic in `D: Disk`. `pub type Store = Engine<Linux>` and `pub type View = view::View<Linux>`.

**Keys.** Inside the store a key has one byte in front: `ROW` (0) or `RECORD` (1). So one sorted map holds both, rows first.

**Places.** `at` is where a value stands: a position in the log, or an offset in a base or a top. A record's or a node's `at` is that of its 36-byte CID, and `length` counts the
block's bytes without it. A row's `at` is that of its value. 0 is no place, and means "deleted".

### `files`: a base or a top

```rust
pub enum Kind { Top, Base, AsIs, Holed }              // AsIs: written without a walk, since the repo is damaged. Holed: keys are missing too, and nobody knows which
pub struct Stamp { pub kind: Kind, pub account: u32, pub position: u64, pub base: u64, pub head: Option<Head> }   // base: a top's, or 0

impl<'a, F: DiskFile> Writer<'a, F> {                 // buffers, and writes the file from front to back
    pub fn new(file: &'a F, secret: u64, stamp: Stamp) -> io::Result<Self>;   // begins the CAR, if there is a head. Its tables are in memory until the end
    pub fn large(file: Whose<'a, F>, secret: u64, stamp: Stamp, room: Maker<F>) -> io::Result<Self>;   // the same, but the tables are sorted on the disk once they are more than 8 MB
    pub fn expect(&mut self, keys: usize);            // how many come, about, so that there is room for their places at once
    pub fn block(&mut self, cid: &Cid, rev: u64, bytes: &[u8]) -> io::Result<()>;                  // the commit, then nodes in preorder
    pub fn record(&mut self, key: &[u8], cid: &Cid, rev: u64, bytes: &[u8]) -> io::Result<()>;     // keys in order, after all blocks
    pub fn gone(&mut self, key: &[u8]);               // in a top: the base's record is deleted. In order with the records
    pub fn row(&mut self, key: &[u8], value: &[u8]) -> io::Result<()>;        // in order, after all records
    pub fn lost(&mut self, key: &[u8], rev: u64) -> io::Result<()>;           // the key is there, and asking for its value gives Failed
    pub fn finish(self) -> io::Result<u64>;           // the tables and the header. The file's length. Doesn't sync
    pub fn end_here(self) -> io::Result<Ending<'a, F>>;   // the same in steps: `go_on(room)` until it says true
    // For load.rt, which looks for the records that are there twice by itself
    pub fn first(&mut self, key: &[u8], cid: &Cid, rev: u64, bytes: &[u8]) -> io::Result<u64>;            // a record that isn't there yet: its place
    pub fn again(&mut self, key: &[u8], cid: &Cid, rev: u64, bytes: &[u8], at: u64) -> io::Result<()>;    // another key of the one there
    pub fn read(&self, at: u64, length: usize) -> io::Result<Vec<u8>>;                                    // of what was written so far
}
impl<F: DiskFile> Table<F> {
    pub fn open(file: F, secret: u64, reads: Reads) -> Result<Table<F>, ReadError>;    // reads and checks the header and the fences
    pub fn stamp(&self) -> &Stamp;
    pub fn find(&self, key: &[u8], reads: Reads) -> Result<Option<Found>, ReadError>;  // key: with its byte in front, here and below
    pub fn cursor(&self, from: &[u8], reverse: bool) -> Cursor;                        // forward: the first key >= from. Reverse: the last key < from
    pub fn next(&self, cursor: &mut Cursor, reads: Reads) -> Result<Option<(Vec<u8>, Found)>, ReadError>;
    pub fn digests(&self, prefix: u64, from: usize, room: usize, reads: Reads) -> Result<(Vec<Copy>, Option<usize>), ReadError>;
        // every entry with these first 8 bytes of a digest (big-endian), `room` at a time. `from`: 0, or what the last call gave to go on with
    pub fn key_of(&self, copy: &Copy, reads: Reads) -> Result<Option<Vec<u8>>, ReadError>;       // a record's key. None for a node or the commit
    pub fn block(&self, at: u64, length: u32, sum: u64, reads: Reads) -> Result<(Cid, Vec<u8>), ReadError>;  // Failed if it hasn't this sum, here and below
    pub fn row(&self, at: u64, length: u32, sum: u64, reads: Reads) -> Result<Vec<u8>, ReadError>;
    pub fn starts_with(&self, at: u64, cid: &Cid, reads: Reads) -> Result<bool, ReadError>;                  // a look at 36 bytes. Only a yes is certain
    pub fn pieces(&self, first: u64, room: usize, reads: Reads) -> Result<Vec<u8>, ReadError>;               // the CAR as it is, from the 64 KB with this number on
    pub fn car_length(&self) -> u64;                  // complete for a base, and for a top without one
}
pub enum Found { Gone, At { at: u64, length: u32, rev: u64, sum: u64 } }        // rev is 0 for a row
pub struct Copy { pub at: u64, pub length: u32, pub rev: u64, pub sum: u64, pub page: u32 }
```

The CAR comes first among a file's regions and grows as it is written, and the header is written last, so a file without a good header is one that was never finished. A sum that is wrong
gives `Failed`, never another answer.

### `view`, for the housekeeper

```rust
pub(crate) enum Source { Log, Top, Base }
pub(crate) struct Placed { pub source: Source, pub at: u64, pub length: u32, pub rev: u64, pub sum: u64 }
impl<D: Disk> View<D> {
    pub(crate) fn merged(&self, from: Vec<u8>, reverse: bool, with_base: bool, count: usize) -> Merged<D>;      // tail, top and base as one sorted map, deleted keys included. count: how many are wanted, if few
    pub(crate) fn step(&self, merged: &mut Merged<D>) -> Result<Option<(Vec<u8>, Option<Placed>)>, ReadError>;  // None: deleted, by the tail or the top
    pub(crate) fn find_block(&self, cid: &Cid) -> Result<Option<(Placed, Vec<u8>)>, ReadError>;
    pub(crate) fn fetch(&self, placed: &Placed) -> Result<(Cid, Vec<u8>), ReadError>;  // of a record or a node
    pub(crate) fn fetch_row(&self, placed: &Placed) -> Result<Vec<u8>, ReadError>;
    pub(crate) fn fetch_all(&self, all: &[Placed], reads: Reads) -> Result<Vec<Result<(Cid, Vec<u8>), ReadError>>, ReadError>;  // several, with few reads
    pub(crate) fn pair(&self) -> Result<(Option<Arc<Table<D::File>>>, Option<Arc<Table<D::File>>>), ReadError>; // top, base
}
```

### Locks

| Lock | What is under it | Taken by |
|---|---|---|
| `Shared::state` | the index: accounts, their last commits, which maps and files they have; the end of what was applied | `submit`, making a view, the sync thread after each group (below), the housekeeper for one account at a time |
| `Shared::feed` | the notes, and the last 32 MB of events | the same, and consumers |
| `Log::queue` | the groups that wait, the list of segments, `log/next`, and the pen while nobody writes | `submit`, the sync thread before and after each group, reads of what isn't durable yet |
| an account's `Map` | its entries in the log | `submit`, reads of a view |
| `Rows::halves` | the rows that were read lately | reads of a row |
| `OpenFiles::list`, a `Kept`'s | open files | reads of a view, the housekeeper |
| `Shared::loading` | the accounts for which a repository comes as a whole, and how often the housekeeper has named files of theirs since | `load`, `submit` of such a one, the housekeeper |
| `Shared::waiting`, `wakes`, `calls` | who waits for what; whom to wake; whether the housekeeper has something to do | whoever waits, the sync thread |
| `Shared::watches` | who waits for which of the server's own rows | `submit` of a batch that has such a row, before it takes any other |
| `Shared::mark` | `log/mark` | the housekeeper, `close`, and the sync thread before each group |

**The order is `state`, `feed`, and then one of the others**, and while one of those is held nothing else is taken. No lock is held during a read, a write or a sync, but for the mark's. Under that one `Log::queue` is
taken for a moment, to see whether the log is at rest, and the sync thread holds nothing else when it waits for it. A group becomes durable first, then the sync thread takes `state` for a moment: `submit` holds that from giving a batch its place until the index and the feed have it, so after that every event of the group is there.
**No callback runs under a lock** (`when_durable`, `on_events`, `on_rows`, `Options::report`), so they may call the store.

### `engine`, for the housekeeper and for `load`

```rust
impl<D: Disk> Shared<D> {
    pub(crate) fn wants_next(&self) -> bool;                              // log/next was taken, or there is none yet
    pub(crate) fn give_next(&self, file: D::File, length: u64);           // log/next, full of zeros and synced
    pub(crate) fn refuse_next(&self);                                     // the disk doesn't take one: from here on it's `Full` and not `NotYet`, until give_next
    pub(crate) fn sync_mark(&self) -> io::Result<()>;                     // if it has changed. It says that the log is at rest, if it is
    pub(crate) fn is_at_rest(&self) -> bool;                              // the log is, and the mark says so: whoever writes next calls the housekeeper
    pub(crate) fn roll(&self) -> Result<(), SubmitError>;                 // an empty batch that begins a new segment, if the newest one has a group
    pub(crate) fn segments(&self) -> Vec<(u64, u64)>;                     // first position, and when it was begun (ms), oldest first
    pub(crate) fn drop_segment(&self, before: u64) -> Option<String>;     // forgets the oldest one if nobody needs it, and gives its name, to be removed. before: where the older checkpoint begins
    pub(crate) fn forget_events(&self, before_ms: u64) -> Option<u64>;    // the position of the oldest that is left
    pub(crate) fn touch(&self) -> Result<Ticket, SubmitError>;            // an empty batch
    pub(crate) fn begin_files(&self, account: u32) -> Option<View<D>>;    // starts a new map for the account. The view's version is the position P
    pub(crate) fn submit_files(&self, files: &Files) -> Result<Ticket, SubmitError>;   // Files { account, top, base, forget }
    pub(crate) fn wait(&self, ticket: Ticket) -> io::Result<()>;          // until it is durable
    pub(crate) fn outline(&self) -> Unsynced;                             // what a checkpoint has besides accounts. It becomes an Outline once the log is synced up to its end
    pub(crate) fn image(&self, after: Option<u32>) -> Option<Image>;      // the next account, as a checkpoint has it, under one short lock
    pub(crate) fn figures(&self) -> Figures;                              // the durable end, the end of what was applied, the tail's size
    pub(crate) fn needs(&self) -> Vec<Need>;                              // each account with a tail or something to forget: the oldest position that it needs, its size, forget
    pub(crate) fn retired(&self) -> Vec<String>;                          // files that no durable batch names and no view holds any more: remove them
    pub(crate) fn has_retired(&self) -> bool;                             // whether there are some that a view still holds
    pub(crate) fn named_at_start(&self) -> Vec<(u32, u64, u64)>;          // what the replayed log named, for the sweep
    pub(crate) fn room_for(&self, account: u32) -> Maker<D::File>;        // makes a file without a name, for what a large file's writer puts aside
    // For load.rt: a view at a position that nobody else has, and how often the housekeeper has named files of the account; the batch that names a load's files. Refused::Changed: see "A repository that comes as a whole"
    pub(crate) fn begin_alone(&self, account: u32) -> Result<(View<D>, u64), SubmitError>;
    pub(crate) fn submit_loaded(&self, batch: Batch, files: &Files, moment: (usize, u64), watched: &[&[u8]]) -> Result<Ticket, Refused>;
}
```

`Files::forget` is the time (ms) at which the oldest record was removed that is still in the base, or 0. It is in the batch and in the index, so that the housekeeper finds the accounts whose 7 days are over.

### Where INTERFACES.md leaves a choice

The store does this, and a model of it has to do the same (`tools/rig/store` does):

1. The parts of a batch take effect in the order of the fields: `expect` and `prev` first, then accounts, commits, `meta`, deletions, events. A batch that deletes an account can't create the
   same DID again (`Conflict`), nor write commits or rows of that account (`Malformed`). Its events are fine.
2. Two commits for one account may be in one batch. The second one's `prev` is the first one's `cid`.
3. `Conflict` also for anything of an account that is gone. `Malformed`: a number that was never given out; an event with a wrong `seq_at`; a `rev` that isn't larger than the last one, while `prev` is right; a key twice in one commit; a key over
   1,024 bytes; more than 32 MB.
4. CIDs are taken on trust. The store doesn't hash what it is given: a block that doesn't fit its CID is served as it came, until the housekeeper copies it. That checks digests. What a read
   gives is what was submitted, or `Failed`, by a sum and not by the digest.
5. Deleting a key that isn't there is no error. The store can't know without reading.
6. `list` and `scan_meta`: `after` is a whole key and exclusive, `prefix` is bytes, and keys come back whole. With `reverse` they go down from `after`, or from the prefix's end. If any value of a list can't be read, all of it is `Failed`.
   A cached view says `Cold` also if it has passed over 1,000 deleted keys. Somebody can make so many, and the event loop shouldn't go through them.
7. `events_after(p, max)`: events with a position above `p`, in order. If there are any, at least one, even if it is larger than `max`. There may be more behind them although `max` isn't reached: one answer goes over 2,048 at the most. A `p` before the oldest event that is kept starts there.
   `gap` is `Forgotten` then, and `next` is where to go on. See "Which events are still there". It is `Lost` if some in front of what the answer has can't be read any more. See "An event that can't be read". An answer without events says that there was none up to the last durable one at that moment. Its `next` can be further on than `p`, over
   events of accounts that are gone, but never behind the last durable one. A cached call that has passed over 2,048 of those says `Cold`, as with a list.
8. `last_event` is the last one ever given, also when none is kept any more, and also if its account was deleted. `None` only in a store that never had an event.
9. `first_event_since(t)`: the first kept event with `time_ms >= t`, in the order of positions. If 2,048 or more of accounts that are gone come first, it is one of these: its time isn't older either, and no event that somebody could get is passed over.
10. `when_durable` calls at once, on the caller's thread, if the ticket is durable already and its events can be read, or if the store is closed. Otherwise on the sync thread, in the order of the tickets, with no lock held.
    `now` gives the ticket of everything that was submitted before the call. With nothing under way that one is durable already.
11. `on_events` adds one more to be called. After each group with events, on the sync thread, with no lock held.
12. `reserve_account` counts from 1. A number that was used is never given again, also not after its account was deleted. One that was only reserved may be given again after a restart.
13. `view(0)` always gives a view. `head` is `None` for an account without a commit, and `export` then gives nothing.
14. **`export(since)` gives every block of the repo as it is now that came in after `since`, and may give a record that is older.** That happens when a commit wrote a record again that was there already. The store sees the key and the CID in the
    commit, but not that the key had this CID before, as that may be on disk only. To give exactly the reference's blocks, each key would need a second `rev` in every table, and records under several keys a history. An extra block does no harm: the receiver has it already.
    A node's `rev` is that of the last commit that brought it, so a node that was removed and came back has the new one.
    The last commit's own block is given only if its `rev` is above `since`: `export(since)` with the repo's newest `rev`, or a later one, gives nothing at all.

    **A record may have the bytes of a node**, also of one of its own repo's tree, and both have the same CID. A batch keeps such a block once. If the first commit of a batch writes the record, and the second one takes it away so that the
    node comes back, the block at that place has two revs. For a walk the node's counts (`View::rev_as_node`). With the record's, which is older, the walk would believe that nothing beneath the node is newer, and leave
    out what came with the second commit. The housekeeper takes the rev for the account's file from the same search. In two batches the block has two places, and the later one has the later rev.
15. `load`: `Conflict` if there is no such account, or another repository is on its way for it. `NotYet` also in the first moment after a start, until the housekeeper has removed what a crash left. The calls come in one order: `block` for the commit and then each node in
    preorder, `begin_kind` before the first `row` of that kind, `record` and `again` in the order of the keys, `end_base` until it says true, `begin_rows`, `rows` until it says true, `submit`. Any other order is an `InvalidInput`. That a block has the digest that its CID says, that
    the nodes are the tree of these records, and that a record comes only once by `record`, is for the caller to see to, as with a batch.
16. `on_rows` adds one more to be called, after each batch that gives a value to a row of owner 0 whose key begins with one of `beginnings`. On the thread that submits it, with no lock held, once whoever looks finds the row. That row needn't be durable. Once for a batch, however many such rows it has,
    and never for one that only deletes them or that is refused.

## The index in memory

For each account, about 200 bytes: DID, commit, `rev`, MST root, the positions of its base and top, the oldest position it still needs from the log.
For each DID, about 100 bytes to find its number. Together 30 MB at 100,000 accounts, 150 MB at 500,000.

For the tail, by account:

- by key: `(key, position of the batch) -> place, or deleted`. Rows and records share the map, with a byte in front that tells them apart.
- by digest: `(first 8 bytes of the digest, place of the block, place of its key or 0) -> length, rev`.

**The 8 bytes only narrow the search.** A client chooses its records, so it can find two with equal first 8 bytes in about 2^32 hashes, and put
both into one batch. As their places differ, both have an entry. So has each key of a record that is stored under several keys. Every lookup goes
through *all* entries with these 8 bytes and compares the whole CID, which stands in front of each block. The same holds for the table in a file. If another CID
stands there, the whole block is read and checked, as that may be damage and not another record.

Old entries stay beside the new ones. A view knows its version and ignores what is newer, so it costs nothing to make one, and a commit
in between takes nothing away from it.

An account's tail is a list of maps, usually one. **A view holds the maps, the pair and the log's segments that there were when it was made**, each by a
counted reference. When the housekeeper starts on an account, it begins a new map; the older ones don't change any more. When the new
pair is named, the account lets go of the older maps, but a view that still has them keeps them, with the open files that belong to them. So a long
export reads the state it began with to its end. The memory is freed when the last view goes. An export that runs for hours can hold a map and a segment for as
long, so the server should limit the time.

A create adds one entry by key (170 bytes and the key) and about 7.5 by digest (80 each), so about 800 bytes: 65 MB for a day of 79,000 commits, which is
the load of cocoon's set. **The limit is 256 MB.** When the tail reaches it, the housekeeper starts writing tops at once and doesn't wait for the
events' retention. If it can't keep up and the tail reaches twice the limit, `submit` answers `Full`.

## Base and top

Both have one format, so there is one reader and one writer:

```
header   256 bytes: magic, account, position, commit, rev, MST root, the regions' places, its sum
car      a complete CAR file: header, commit, nodes in preorder, records in the order of their keys
rows     values of private rows. Not in the CAR, so that no export can touch them
keys     pages of up to 4 KB: key (without what it shares with the one before), kind, place, rev, the value's sum
fences   for each page a key that parts it from the page before. Kept in memory while the file is open
digests  sorted, 40 bytes each: first 8 bytes of the digest, place, rev, the block's sum, and for a record the page that holds its key
pieces   the sum of each 64 KB of the CAR
```

**A fence is no longer than it has to be**: as much of its page's first key as tells that from the last key of the page before (`write_fence`). It comes after every key of that page, and not after any of its own, and more a search doesn't need. It was the whole first key at first. With keys of 900 bytes, four of
which fill a page, the fences were a quarter of the file then, and all of them are read when somebody opens it: an account whose records name four million blobs took 1 GB of memory each time that somebody looked at it. With fences of some ten bytes it is 50 MB. A program from before reads these files, as it only ever asked that
the fences ascend, and this one reads the old ones.

**Open files have a budget for their memory** (`kept.rt`, `Options::open_bytes`, 256 MB) besides one for their number. Those that nobody has read for the longest time are closed when they have more together. So neither many accounts that somebody looks at one after another nor old files with long fences can pass it, but for the
last one that was opened: whoever opened that is about to read it, and to open it anew for each read would take longer than anything else. An account whose fences alone would pass it shouldn't get there. `View::fences` and `Load::fences` say how much they are, and `Engine::most_fences`, half of the budget, is what the server refuses to go beyond.
Only what a page's first key shares with the key before makes a fence long. To write each as what it adds to the one before wouldn't help: where some twenty keys share 900 bytes and the next twenty share others, a page nearly always begins among such keys, and its fence has 700 bytes of which the one before it has 11. That is a sixth of the file, and no account comes to a hundredth by itself. While one thread opens a file the others wait for it, so that nobody has its fences twice.

A reader looks into the tail, then the top, then the base. A top may say "deleted", which hides the base's record.

- `record`: the fences give the page, the page the place, the place the record: 2 reads when warm. For an account up to 16 KB, which
  more than half are, the first read has brought the whole file.
- `blocks().get(cid)`: digests are spread evenly, so the first guess is right to about 280 entries of the 320,000 of the largest account.
  1 or 2 reads for the table and 1 for the block. A client can crowd its digests together by trying many records, so there are at most 3 guesses, and
  then a binary search: at most 12 more reads for that account.
- `list`: three sorted lists merged. The records lie next to each other in the order of their keys, so one read gives many: see "Reads that are joined".
- `export`: without a tail and with an empty top, the CAR region as it is, in pieces of 64 KB, each checked first. Otherwise a walk from the root that takes each block from where it is.
  A whole one goes along the files: their nodes stand in the order of the walk, so the next one is mostly just behind the last one (`stream.rt`). If it isn't, it is looked for by its digest, and the walk goes on from there. `View::nodes` gives the same to whoever walks through the tree for something else.
  With `since`, a node whose `rev` isn't newer ends the walk there, since nothing beneath it can be newer.

### Reads that are joined

A read from the page cache costs a call of the system, about 0.8 us, and hardly more for 8 KB than for 300 bytes. So lists, `scan_meta` and exports find all the places first. Then `many.rt` sorts them, and reads together what is at most 8 KB
apart, in at most 128 KB. Each value is still checked by itself. If the disk refuses such a read, each value is read alone, so a bad sector takes only its own value with it. `Cold` is said of all of them: the thread that
may wait reads them all together too.

**Rows that were read lately stay in memory** (`rows.rt`, `Options::row_bytes`, 16 MB, values up to 1 KB). Nearly every request reads its account's row, and mostly nobody has changed it. An entry has the row, its value, and where that comes from: a place in the log, or
the account's top. Neither ever says anything else, so a write has nothing to take out. A visitor chooses keys here, as with a handle that he asks for, so the maps have a random seed. In Rattle `HashMap::new()` doesn't. Whoever looks has the current source in hand, from the index, and an old view has its own.

**Nodes that were written or read lately stay there too** (`nodes.rt`, `Options::node_bytes`, 8 MB, nodes up to 8 KB). A write goes from the root of the tree to its key's place, along eight nodes in a repo of 10,000 records, and mostly the write before it has made
all of them. Each was a read of its own. An entry belongs to one account: a CID says what a node is, but not whose, and a repo that lacks one is damaged whoever else has it. Imports leave nothing here, nor does a walk that may wait for the disk, or they would push out all
the others. Damage to a node that is in memory shows only when the housekeeper reads it, or after the next start.

**So do the batches that came to the disk last** (`log.rt`, `Options::recent_bytes`, 4 MB, none that takes more than an eighth of it). They are the ones that waited for the disk, so to keep them costs no copy. Whatever has a place in the log is looked for there first, and
its sum is checked as if it came from the disk. Most of what a client asks for has just been written: a session that goes on, a record that somebody changes or deletes. A refreshSession made five reads and makes one in three times. Damage to what is in memory shows
later here too.

Measured (CPU time in us, the best of four runs by turns, and in brackets the median):

| | one read for each | now |
|---|---|---|
| a list of 100 from an account's files | 142 (172) | 44 (62) |
| from the log, a commit for each record | 144 (156) | 55 (69) |
| from the log, all in one commit | 133 (155) | 32 (38) |
| a row from a file | 2.1 (2.4) | 0.1 (0.2) |
| a row from the log | 1.0 (1.2) | 0.1 (0.1) |
| an export of 10,000 records from the files, with a commit since | 51,000 (62,300) | 14,300 (19,200) |
| of 1,000 records from the log, a commit for each | 2,300 (2,580) | 1,200 (1,600) |

An export's walk can't know all its nodes beforehand, as each comes from the one before. In a file `stream.rt` goes along them. In the log the nodes of one commit stand together, so if a node is less than 8 KB from the last one, the walk
reads the 8 KB around it and keeps them (`Near` in `many.rt`). With commits of 200 records an export costs 0.79 times as much CPU with that. With a commit for each record, as most real accounts are, it gains nothing, and what it loses is within the noise. These are from 60 pairs.

**What stands all over the log is read from its end to its beginning** (`gathered.rt`). Somebody who writes one record at a time has a commit for each, 8 KB from the next, and if he does that in several collections, neighbours by their keys aren't
neighbours in the log. 10,000 likes, posts and follows by turns took an export 9,600 reads, and 58% of its CPU time. Now up to 16,384 records, or 4 MB of them, are looked up first, and read together with all that is between them wherever a gap costs less than a
call: 10 KB. The nodes come along. Nobody knows their places before the nodes above them are read, but a node is never newer than the one above it, and stands right in front of the last record that was written beneath it. So whoever goes backwards knows of each node
before he gets there. An event loop doesn't do such a thing, it hands the export to a thread (`Cold`). Until they are sent these records and nodes stay in memory, up to 8 MB, and `Export::held` counts them. So only four exports do this at a time, and the others take 512 KB at once.

**With one collection and a commit for each record nothing is gathered.** There the order of the keys is that of the log. To read the 8 KB to the next record costs what a call costs (1.1 us, and 1.2 to copy them), and the tables that are needed to find the nodes come on top. 10,000 records took 55.4 million
instructions of the program's own and 880 reads if gathered, and 49.2 million and 3,133 one after the other. In time that was the same (0.88 and 0.90 of what it took before, 25 turns on the same data), and nothing has to wait in memory.

It was 32 KB first. That gained as much for large commits (0.8), but with a commit for each record it cost 1.05 times as much: the walk copied 29 MB more to save 500 calls. With those 32 KB an export of 10,000 records that came in one commit went from 14,600 us (16,500) to 10,000 (13,700).

The gap and the size of a list's reads are the best of seven pairs that were tried, though those between 4 and 16 KB differ by little. A list of an account that writes among many others has nothing to join in the log. Then it costs what it did.

### Why two files, and not one

One file, rewritten whole, was my first plan. Simulated: 100,000 accounts, 26.9 million records, half of the accounts with 9 or fewer, 30% write
on a day, 1 commit in 20 deletes or replaces a record (`tools/probes/amplify.rs`; the policy only, no IO):

| commits a day | whole file each time | base and top | and removed records gone in 7 days |
|---|---|---|---|
| 79,000 (cocoon's set) | 12.2 GB, 155 KB a commit | 1.7 GB, 21 KB | **1.9 GB, 25 KB** |
| 300,000 | 17.2 GB, 58 KB | 2.5 GB, 8.4 KB | 3.1 GB, 10 KB |
| 1,000,000 | 32.3 GB, 32 KB | 6.1 GB, 6.1 KB | 6.2 GB, 6.2 KB |

The log comes on top: 8 KB a commit that is alone in its group, twice because of the zeros. So about 40 KB a commit on a quiet server, against
198 KB for cocoon, and nearly all of it sequential.

**The rules as they are in `policy.rt`**, over 70 days (`tools/tests/src/policy.rs`; no IO again, and 800 bytes of tail for a commit, as above):

| commits a day | files a commit | tail, at most | a removed record is in a base for at most |
|---|---|---|---|
| 79,000 | 23.7 KB | 65 MB | 7.02 days |
| 300,000 | 10.3 KB | 229 MB | 7.01 days |
| 1,000,000 | 9.3 KB | 255 MB, the limit | 7.01 days |
| 1,000,000, without a limit | 6.5 KB | 765 MB | 7.01 days |

So the first two rows are as the table above has them. In the third the memory limits it and not the log: the tail reaches `Options::tail_bytes` before the oldest segment is to go, and accounts are written earlier than they had to be.

**The 67 MB account that posts once a day** had to be copied whole for each post. Now its top grows by about 1 KB a day from about 5 KB, and its
base is copied when the top reaches an eighth of it, which takes years. If it deletes a record, once within 7 days.

The rules, with their reasons:

1. **Rows are never in a base.** They are small, change often (sessions), and hold what has to disappear quickly (password hashes, tokens, emails).
2. **A repo below 64 KB has no base**, just a top with everything. That is most accounts, so there are about 1.3 files per account.
3. **A new base when the top's repo part passes 1/8 of the base,** or when a record that was removed has been in the base for 7 days
   (`Options::forget_after`). 1/4 and 1/16 differ little in the simulation at the first two loads; at the third, 1/16 costs 30% more.
4. **As late as possible:** an account's tail is written to a top only when the oldest segment is to go, or the tail is at its limit. By then most
   MST nodes in it are dead, and an account that wrote 50 times costs one file.

### Writing one, safe at every step

| Step | If it crashes after this step |
|---|---|
| 1. Under the lock: note the position P, and let later entries go to a new map. Wait until the log is durable up to P | nothing has happened |
| 2. Write `account-P.top` (and `.base`) and `fsync` each | files that nothing refers to; removed at the next start |
| 3. `fsync` the directory | the same |
| 4. If somebody copies the store, wait for the copies, a minute at the most ("Backups"). Submit a batch `files {account, P, base}`, and wait until it is durable | before: as above. After: the new files count, and the old ones are the ones that nothing refers to |
| 5. Remove the old files, once no view holds them | a removal that didn't last is repeated at the next start |

A `files` batch is applied like any other, so replaying the log gives the same state. In step 2 every block's digest is checked, and the walk
from the root must meet the same records, in the same order, as the table by key.

**An account must never hold the log for good.** If something in it can't be read or doesn't fit together, the account gets a top *as it is*: every live key and every block that the tail and the old top have, without a walk, and the header says so.
What can't be read is left out for good, and asking for it gives `Failed`. If a part of the old top's keys is lost, nobody knows which keys those were, so asking for any key that isn't there gives `Failed` as well (`Kind::Holed`). A damaged repo
costs its owner the export and not everybody the disk.

**It doesn't happen at once,** as what is left out can't come back. The first failure is reported, and for a day (`Options::patience_ms`) after the segment should have gone the account is only tried again, so that its owner can put a file back from
a backup. My first rule was three rounds in a row, which can be a quarter of a minute. Those still decide if the disk or the memory is full, since then others can't write. Only a full disk stops the housekeeper, and then `Full` stops the writers too.

**What names the pair.** The index has one entry for each account with two positions, that of the top and that of the base (or 0). They change only by
a `files` batch, which names both, and a batch is there entirely or not at all. So base and top change as one, by one write to the log, and **no
file is ever renamed**: a new one gets its final name at once, and means nothing until a batch names it. In addition the header of a top
says which base it continues, and a reader that opens the pair checks it, with the account and both positions. A mismatch is `Failed` and never data.

A view takes both positions together under the lock, opens both files, and keeps both descriptors. If a new pair comes meanwhile, the view stays
with the old one, whose files live on without a name for as long as they are open.

**What nothing names is garbage.** After the replay the index knows every current pair. The housekeeper lists the directories and removes every
other file, also newer ones, which a crash left between steps 2 and 4. It does so before it writes its first file.

**No two files ever have the same name**, whatever became of the first. A file is called by the account and by the position up to which it has it. Whoever keeps copies of these files elsewhere goes by the name, and a name that came again
would have the copy of another file: with other contents, or as the continuation of another base. That could happen in two ways, and `Housekeeper::begin` closes both:

- An attempt comes to nothing after its files are whole, as the disk doesn't take something behind that. Nobody writes anything, and the next attempt is at the same position, perhaps with a new base where the first had none. So an empty batch comes before a round
  whenever nothing else has since the last one.
- A crash undoes the last batches. Others come, and end at the same position. So each round waits until the last position that names a file is on the disk, and only then makes the first file. A process begins behind all that it finds.

A round is of 500 accounts at the most (`Options::round`), however many are due, and it has the views of all of them from its beginning on. They copy nothing: a view shares the maps, which stay in the tail anyway until the new files are named, and the old files stay until then too. What
others write to these accounts during the round goes to one new map for each, and into the next files. With one account of several GB among them that is as long as this one takes.

This costs an empty page of the log and a sync for each round on a store where nobody writes, and nothing more than one wait for a sync elsewhere. With `bin/load` nothing else shows: two runs each before and after, of 5,000 accounts with 270 records at two writers' full speed, took 14 to 18 s for 100,000 commits,
with 911 MB of memory at most, give or take 2, and 770 MB of files, give or take 5. With 40 accounts of 20,000 records the files took 50 MB more at their most, 730 MB, for the same time and memory. The disk of the random tests knows each name that a whole file ever had, over all crashes, and refuses it to another (`names.rs`, `Sim::create`).

If the account was deleted meanwhile, step 4 gives `Conflict` and the new files are removed. If the disk is full, step 2 fails, the half-written file is
removed, and the housekeeper tries again later.

A view opens its files without a lock, when it first needs them. **Until it is dropped the pair is held**, so its files aren't removed: the housekeeper removes files only when no view has
the pair any more. So a view never finds that a file has vanished, and never has to start over.

### A repository that comes as a whole

An account that moves here brings all that it ever wrote. As ordinary batches that goes to the log, then into the tail, and from there the housekeeper writes it into the account's files, several times if it comes in several parts: 353 MB of a million records were
2.2 GB written, and 450 MB of memory. And whoever is cut off halfway has half a repository.

`Store::load` writes the account's next base and top straight away, and nothing of it goes through the log but one small batch at the end. That one has the commit, without its changes, and the part `files` that names the two files, together with whatever else the caller wants to happen
at that moment. So the repository is there entirely or not at all, for everybody, and after a crash too: it is one batch.

| Step | If it ends after this step, by a crash or as the caller drops it |
|---|---|
| 1. An empty batch, so that a position P1 is this load's alone, and another behind it. Wait until they are durable | nothing has happened |
| 2. Write the base for P1: the commit, the nodes, the records, the tables. Put the rows that come with them aside and sort them | files that nothing names, removed at once or at the next start |
| 3. The same for P2, now that the base is whole. Write the top for it: the account's rows as they are at P2, each as the caller says that it is to be, and the new ones in between | the same |
| 4. `fsync` both, and the directory | the same |
| 5. Submit the batch, under the lock and with a look at what has changed since P2 | it is there or not, as any batch |

**Rows that change meanwhile.** The account may go on: its sessions, its moderators and its owner write rows. All that comes behind P2 stays in the tail when the files are named, as `forget` drops only what is up to the top's position, and so it counts and not what the top says. That is right
for a row that has nothing to do with the repository. The caller names the beginnings of those that have (`watched`): what the caller made of them would be wrong if one changed. Then the batch isn't taken, and says `Changed`: the caller makes the top again, from the rows as they are now, and
keeps the base, which has most of the bytes. What the caller expects by `Batch::expect` is looked at too, as always, and another commit that came first makes it a `Conflict`.

**An account that has lost rows gets no repository this way.** If a page of an account's keys was damaged, its top says so (`Kind::Holed`), and asking for any key that isn't there is an error. A new top would say that these rows were never there. So `load` and `begin_rows` refuse, with an error that says why. If one
row can't be read, but its key is known, the load ends when it comes to that. Whoever has such an account puts its file back from a backup, or deletes the account.

**The housekeeper and a load.** While a load lasts he leaves the account's files alone, or they would have a top with a position above the load's own. If the tail is at its limit he can't, or a large account could stop everybody. So `Shared::loading` counts how often he has
named files for it, and a load that finds another number than at P2 begins with its top again. The other way round, his own files may be written from a state in front of the load's batch, and be ready behind it. If he named them then, the old repository would be back. So the
index remembers where the last load of an account ended (`renewed`), and a `files` part with an older top is a `Conflict`. A test found that: a file of rows was lost under threads.

**Memory.** The records and nodes only pass through. What grows with their number is an entry for each in the table by digest, the pages of keys, and the rows. All of these go to a file without a name: the pages 257 at a time, and with them their fences, and the rest sorted in runs of 8 MB, or of 16 after a thousand of them, which are joined at the end with
16 MB in memory for all runs together, and never less than 4 KB for each. So nothing in memory grows with what comes, but for 2 bytes for each page of 4 KB. Which records are there already is for the caller to know, who has a place for each block anyway. The housekeeper, who writes large accounts with the same `Writer`, has 11 bytes for
each record for that, and 8 more on his walk. Whatever was put aside is checked against a keyed sum when it is read again: a damaged run ends the load, and nothing comes of it.

**Room.** What is written begins to go to the disk every 16 MB (`begin_sync`), so that the `fsync` at the end is short and others' syncs don't wait for it. A full disk ends a load with that error, and what it has written goes. The old files stay until nobody has them open, so for a while the disk has both.

**What an older program does with it.** The batch has only parts that there always were, and the files are like all others. So a program from before `load` opens the store.

**Tested.** The loads take part in the tests of crashes: with a random life, and a crash, an error or a full disk at every operation, the account has the old repository or the new one, and what the model has of its rows, and no other account sees a difference. With threads, writers of the same account go on
beside loads that take long, and at the end all agree with the model. And `tools/rig/tests/tests/store.rs` asks this store and the model of the rig the same.

### Does the housekeeper keep up?

It is one thread, and a commit costs it more than it costs `submit`. **Measured** with `bin/load`: two threads that submit creates as fast as they can, accounts drawn evenly, and everything at a tenth of the usual size, a tail of 26 MB. So 10,000 accounts
stand for 100,000. (Nice 19 on a busy machine, so the housekeeper waited for a CPU as long as it had one.)

| | what lasts | the housekeeper's CPU |
|---|---|---|
| 10,000 accounts with 20 records | 8,500 creates/s | 35% |
| 10,000 with 270 records | 2,500 to 3,000/s | 45% |
| 40 with 20,000 records | 10,000/s on average, with one stop of 2 to 3 s | up to 84% |
| 10,000 with 270 records, at 1,500/s for a minute | nothing was refused, and the tail stayed at its limit | 8 to 14% |

What comes beyond that goes into the tail, up to twice its limit, and then `submit` says `Full`. Nothing is lost, and the tail shrinks again as soon as less comes. With the usual limit, 550,000 creates beyond the pace fit in before the first `Full`. A server
with 100,000 accounts has about one create a second, so this is a matter of attacks, and of many imports at once that each fit into a batch. If it's ever too little: the work splits by account, so a second thread would do, or a higher limit.

**With nothing to do it sleeps.** It looks every 10 seconds (`Options::mark_ms`) at what is due, and once the mark says that the log is at rest, only every 10 minutes (`QUIET`), unless a checkpoint is being written, a file waits to be removed or something has failed. The first write
after that calls it. What gets old meanwhile, such as events and deleted records, goes up to 10 minutes later.

### Which clock

The owner's clock (`Options::clock`) may be wrong and be set back or forwards at any time. It's for the times that are written and that a later start reads: when a segment was begun, an event happened, a checkpoint was written, a record was removed.
`policy.rt` compares those, and takes one that is ahead of now for one that says nothing.

**Events that are gone don't come back**, so they don't go because the clock is ahead for a moment (`Ages` in housekeeper.rt). If the housekeeper sees that it was set forwards by a minute or more, their age goes on by the time from before, for as long as events are kept. After that nobody is short of
anything. Without it a single look at a clock that was 25 hours ahead forgot all events, and every consumer that came back had a gap (`events_outlast_a_clock_that_is_ahead_for_a_moment`, waits.rs). A start by such a clock can't be told from one after a long rest.

**Whatever waits inside the process goes by `Options::steady` instead**, the milliseconds since the store was opened, which nobody can set: when to try again what the disk didn't take (the next segment, files, a checkpoint), when to look at a damaged account or a lost
event again, and when the mark is due. Before that they went by the owner's clock too, and the housekeeper kept the time until which he waited after the next segment couldn't be made, also when a later attempt had worked. If the clock was then set back to just those
five seconds, he waited once more, though nothing was wrong, and whoever needed the segment heard `NotYet` for so long.

### Removing a segment

A segment goes when all of these hold: no account needs a position in it, both kept checkpoints start after it, and its last event is older than
`Options::keep_events_ms` (25 hours by default). A backup holds none ("Backups"). Nothing needs to be written for that. If the removal doesn't last, the
segment is there again after a crash, and goes again.

- **Nothing is removed on the word of a batch that isn't durable**, a segment or an account's file. A crash could undo the deletion or the new pair, and then the old files are needed.
- **They go oldest first, with a sync of the folder after each.** Otherwise a crash could bring back one and not the next, and a gap in the log has to mean damage.

### Which events are still there

Those from the last `Options::keep_events_ms`, and perhaps some that are older. Between the oldest that is there and the last one none is missing, but for those of deleted accounts, and of these none is ever there.
That is all that a subscriber can count on, also across a start.

It is 25 hours, as the server lets a relay ask for the last 24. When both were a day, whoever had been away for longer began with the very event that was forgotten next, and heard of a gap if that happened before its next read. The server names the
number itself (`Config::keep_events_ms` in crates/server), so the default only counts for whoever takes the store without it.

**A start may bring back events that were forgotten.** Forgetting happens in memory, and a start takes the notes of a checkpoint. So whatever was forgotten after that is there again, if its segment is, until the housekeeper's first round. A
subscriber with an old cursor gets a little more than it would have a moment ago, and nothing writes to the disk only to prevent that.

**Events of a deleted account stay hidden then.** The mark of a deletion is forgotten once no event from before it is left, so both can be gone from memory and come back. The newer checkpoint may be damaged too, and the start takes the older one.
In each case the mark comes with the event. If the deletion was before the checkpoint's end, the checkpoint has notes and marks of the same moment, and a mark is kept for as long as any note before it is. If it was
later, the replay meets it, as it goes over all of the log from the checkpoint on.

**A reader that was overtaken is told so.** The feed keeps the position of the last event that was forgotten while it could be read, and `events_after` says `Gap::Forgotten` to whoever asks from before that. It looks at that and at the notes
under one lock, so there is no moment in between. The reader goes on from `next`, also when no event is left, and so hears of each gap once. Three things make that right:

- An event isn't forgotten before it is durable, however old its time is. Nobody could have read it, and nobody would hear of it.
- A deletion hides its account's events once it is durable, and not before. Otherwise a reader would pass over them, a crash could undo the deletion, and they would be there again behind the reader's back.
- A checkpoint has the position too. A start raises it by the events whose segment has gone since, as the checkpoint has notes of them. It may be too careful there: a deletion after the checkpoint may have hidden those before they were
  forgotten, and the reader is told of a gap where it missed nothing. Without a checkpoint the log is there from its origin, so nothing is missing.

**Nobody goes over a million events with the lock held.** A deleted account's events stay in the feed until they are as old as any. One who asks from before them has to pass over all of them, and a stranger can ask for that as often as he can connect: about 25 ns each, so
25 ms for a million, with the feed's lock held, on an event loop. Now one look goes over 2,048 at most (`Feed::answer`). It says by its type whether it has the answer or has to go on, and where, so that nobody takes it for "there is none". `events_after` goes on from there after
50 us, in which others have the feed, and a cached call gives `Cold`, so that the server asks again on a thread for the disk. `first_since` stops after as many.

Forgetting is the same: `give_up` looks for the last event that somebody could have read, and that can be far back. A round of the housekeeper gives up the notes of two blocks at a time, 1,024 at most, and then looks through the marks of deletions, 2,048 at a time. Measured with
a million events whose accounts are all gone, in ms with the lock held, the middle and the longest of seven, or of all pieces, on a busy machine:

| | of 1 account | of 1,000 | of 100,000 | of 1,000,000 |
|---|---|---|---|---|
| forgetting them, before: all at once | 54, 102 | 208, 277 | 414, 846 | 950, 1,418 |
| now: one piece of 977 | 0.05, 3.1 | 0.07, 7.1 | 0.14, 5.5 | 0.43, 9.8 |
| one piece of the marks | 0.002 | 0.05 | 0.12, 3.1 | 0.09, 4.4 |
| one look of somebody who asks from the start | 0.014 | 0.07, 0.12 | 0.67, 0.82 | 0.79, 1.1 |

What that is to everybody else, as a batch needs the feed too (`bin/crowd`, threads and real files, four CPUs of a machine with a load of 75 to 100, four rounds of 3,000 batches, or of 30 s):

| 10 consumers ask again and again from before 300,000 such events | before | now |
|---|---|---|
| `submit`, the middle one (0.006 ms if nobody asks) | 44 to 46 ms | 0.007 ms |
| the longest of 99 in 100, and of all | 170 to 460 ms, 320 to 1,340 ms | 1.4 to 3.9 ms, 11 to 26 ms |
| an answer, the middle one | 50 to 54 ms | 58 to 79 ms |

An event whose time is in the future holds its segment, and what comes after it, until then, or until a later event is old enough: a clock that was ahead for a moment costs disk space on a server where nobody writes afterwards.

## Checkpoints

A checkpoint is the index as bytes, with a checksum: accounts, tail, the marks for events. The tail has keys and places, but **no values**: those stay
in the log. It is written to a temporary name, synced, renamed
and its directory synced. Two are kept, so that a damaged one costs a longer replay and not the store.

Nobody stands still for it. The housekeeper takes one account after the other, each under a short lock, and notes with each **how far that account
is**. So the accounts are of different times. Replay starts at the durable position of when the checkpoint was begun, which is always between two groups, and an account skips what it has already.
An account that was deleted meanwhile may be missing though the log still speaks of it: that is right if its deletion follows, and damage if not.
After the last image comes the outline, with the end of what was applied by then. It is written only once the log is durable up to there, and then the file is synced and gets its name. So no file, not even one
with a temporary name, says more than what is durable.

**Why a replay over images of different times is right.** No part of a batch reads one account to change another. So for what belongs to one account it is enough that
the account skips what its image has. (By reading, that skip only saves work and memory: no image is older than the start of the replay, so whatever is applied a second time is followed by everything that came after it, and the last word is the same. All
tests pass without it. `Restarts` is about a replay that skips.) What accounts share needs a reason of its own:

| Shared | Why it is right after the replay |
|---|---|
| **DIDs** | Made from the accounts at the end of the replay, and not kept up on the way. A DID that was made, deleted and made again while the images were taken belongs to an account that is already there, and the replay of the first one would overwrite its entry and then remove it. |
| rows of owner 0 | It is an account like the others here, with an image and a time of its own |
| events | The outline, taken after the last image, has all up to its end, and the replay skips those as a whole, whoever they are about. Notes whose file is gone since are left out |
| deletions that hide events | In the outline up to its end. One that is replayed writes the same again |
| the next account's number | The largest of the outline's, of every image's and of every replayed creation's, plus one. A number that was given out and never used in a batch may be given out again |
| files to remove | Forgotten at the end. The sweep finds what nothing names |
| how much memory the tail takes | The sum over the accounts, kept up with each change |

One is written after each 128 MB of log, but not before the log has grown by 4 times the last checkpoint's size, and at least every 6 hours.
So it adds at most a quarter to the log's bytes.

## Start and memory

**Measured** (`bin/start`, rustc's code, a busy machine; user and kernel together):

| | time | CPU | memory |
|---|---|---|---|
| **10,000 accounts, 10 million records**, 40,000 commits of a day in the log | **0.2 to 0.5 s** | 0.15 s | **51 MB** |
| the tail at 1.6 times its limit (424 MB): 2 million records that are only in the log, a commit for each 200 | 1.3 to 3.1 s | 0.9 s | 456 MB |

The number of records in the accounts' files doesn't matter, since a start opens none of them. It reads the newest checkpoint and replays at most 128 MB of log or 4 times the
checkpoint's size, and writes the last segment again (64 MB) if the log wasn't at rest. For each segment it asks for room for all of it, first page and all, and reads only as far as its groups go. That much is just what Rattle's heap gives back to the system when it's freed, and a
smaller buffer it would keep for as long as the server runs. Only what is written to takes memory, so a start needs as much as the largest segment has groups, 64 MB at the most. The second row is about as bad as it gets: some days' writes in an hour.

By calculation, for more accounts than were measured:

| | 100,000 accounts | 500,000 | bound |
|---|---|---|---|
| accounts and DIDs | 30 MB | 150 MB | their number |
| tail at 0.8 commits an account and day | 65 MB | 256 MB, the limit, after 19 hours | 256 MB, and twice that if the housekeeper can't keep up |
| open files: fences, handles | about 5 MB | the same | `Options::open_files`, 4,096 of them, and `Options::open_bytes`, 256 MB |
| events for consumers | 32 MB | the same | 32 MB |
| rows that were read lately | 16 MB | the same | `Options::row_bytes`, 16 MB |
| nodes that were written or read lately | 8 MB | the same | `Options::node_bytes`, 8 MB |
| batches that came to the disk last | 4 MB | the same | `Options::recent_bytes`, 4 MB |

`Options::tail_bytes` counts what the entries take, with the room that the maps and the older versions leave free. A test holds the count against an allocator that counts (`tail::a_map_takes_what_it_says`),
and `tools/cost.py` measures it for both compilers:

| bytes a version, taken / counted | rustc | Rattle |
|---|---|---|
| one version of each key, keys in order | 216 / 204 | 205 / 204 |
| the same in any order | 187 / 204 | 205 / 204 |
| two versions of each key | 132 / 124 | 132 / 124 |
| six | 93 / 93 | 90 / 93 |
| forty | 70 / 76 | 81 / 76 |
| copies of blocks | 76 / 80 | 80 / 80 |

It counted too little before: a key with an older version took room for four, and a process needed 1.1 to 2 times what the store said. So the limit is reached with fewer entries now, and means what it says: 256 MB, and 512 MB if more is written than the housekeeper can take, when `submit`
answers `Full`. An import waits by the same figure. `Options::tail_bytes` is the one to lower where that is too much. Two things aren't in the count: what `forget` leaves in a map keeps the room that it had (only after a start, where one map has all),
and what a view keeps that the index has let go.

Under a mixed load for an hour (the rig's, rustc's program, with a sampler of all allocations) the tail had 1.02 to 1.03 times what it counted, without what glibc adds: 28.1 MB for 27.5 after 20 minutes, 61.1 for 59.4 after an hour, with 181,879 keys, 182,864 older versions
and 81,666 copies. In Rattle's program nobody can look inside like that. There the rest of the process, less 24 bytes for each event, stayed at 259 to 261 MB while the tail grew from 80 to 94 MB.

**One batch of an import can add up to 160 MB**, by deletes: each takes 26 bytes and its key of the batch's 32 MB, and 170 bytes and its key in the tail. With a limit of 64 MB others got `Full` because of it in the rig, and with 128 MB and more they didn't.

To know which files nothing refers to, the housekeeper lists the account directories after the start, in the background (measured: 12 ms for 20,000 names,
cached). A crash can leave at most one round's files behind.

## 100,000 accounts are 130,000 files

**Measured** with 20,000 files of 12 KB in 256 directories:

| | time each | CPU each |
|---|---|---|
| write and `fsync`, one by one | 2,082 us | 113 us |
| 500 written and their writeback started, then `fsync` each | 462 us | 53 us |
| 1,000 written, then one `syncfs` | 136 us | 29 us |
| open, read 12 KB, close, all cached | 9.0 us | 8.0 us |
| read 400 bytes of an open file, cached | 0.64 us | 0.64 us |
| open and read 12 KB, data not cached | 122 us median, 2 ms p99 | 30 us |
| unlink | 20 us | 18 us |

- **Syncs.** The simulation writes 34,000 files a day at 79,000 commits and 56,000 at a million. In rounds of 500 that is 16 to 26 s of disk time a day.
  `syncfs` would be faster but also waits for everybody else's data (its longest took 957 ms), so no. On a spinning disk with 25 ms a sync it's 15 to
  25 minutes a day, in the background.
- **Descriptors.** At most 4,096 files are open. The rest are opened when needed. Opening can wait for the disk as well, so a cached view opens
  with `openat2` and `RESOLVE_CACHED` (Linux 5.12). `EAGAIN` means that the name isn't in memory, so `Cold`.
- **Inodes and lost space.** ext4 makes one inode per 16 KB, so 130,000 are those of 2 GB. Half a block lost per file is 0.3 GB of 13.

### Does Rattle allow the calls that don't wait?

What its sources say:

- `read_vectored_with` asks for `flags < 0x200` and nothing else (`library/std/src/io/vectored.rt:200`). `RWF_NOWAIT` is 8.
- `openat2` has two tests (`logic/linux/calls/src/SystemCalls.antt`). `may_pass`: there are options, and they have 24 bytes. `may_start`: the *first* word, the
  open flags, has `O_NOCTTY` and neither `O_ASYNC` nor `O_DIRECT`. `RESOLVE_CACHED` (0x20) goes into the third word, which is free.

An answer that means "not without waiting" or "I don't know that" is `Cold`, never an error: `EAGAIN` and a short read, `EOPNOTSUPP` (a file system
without it), `ENOSYS` and `EINVAL` (a kernel without the call or the flag). The worker then reads without the flag, and only what *that* says can be `Failed`.
On such a system every read goes to a worker: slow, but right. The disk's code finds out once and then doesn't ask again.

## Owner 0

The server's own rows are an account without a repo, so all of them are in its top, **which is rewritten whole each time**. About 150 bytes for
each account (a handle and an email, each pointing to a number): 15 MB at 100,000 and **75 MB at 500,000**. It is rewritten once for each segment
that goes, so a few times a day, and about every 7 minutes at 2,000 creates a second. That is 0.2 MB/s beside a log of 10 to 20 MB/s.
Good enough. If rows that grow with the records ever land there, it isn't, and it needs a base too, which the format allows.

Rows of an account belong to the account. That holds for sessions, preferences, password hashes and rows for blobs.

## Damage

A test changed one bit of a store that was at rest and asked it everything again. Without sums, of 1,998 such bits 161 gave a wrong answer: another record, a record that "isn't there", a CAR with a wrong byte. A digest check
in the server would have found some of them, but not a record that is missing. So now **the store checks what it reads, all of it, against 8 bytes that it has from somewhere else**:

| What is read | Its sum is |
|---|---|
| a block with its CID, or a row's value, in the log | in memory, by key and by digest. A start has it from the batch's text or from the checkpoint, which have sums themselves |
| a record's key in the log, to see if a block is still in the repo | in front of it, and it goes on from the record's sum |
| an event | in front of it. It covers the length, and where the position goes |
| a block or a row's value in a file | in the page of keys or digests that says where it is |
| a page of keys, digests or pieces, and the fences | behind it. It covers which file it is, where in it the page stands, and how long it is. So does each sum in a file |
| 64 KB of a file's CAR, for an export | in a page of pieces |
| a file's header | at its end |
| a checkpoint, a segment's header, the mark | in it. If one is wrong, a start takes the older one or refuses |

A sum is the polynomial of the log's groups with the store's secret, and the length counts too. So one changed bit is always noticed, and any other damage is, but for some of the 2^61 secrets: for a value of 1 MB, at most 1 in
2^43. **What is assumed**, there as here: that the damage at hand isn't one of those that gives the same sum. `Read.antt` says it like that, and has the count of secrets beside it. Somebody who chooses records doesn't know the secret,
and never sees a sum. Somebody who can write to the store's files can read the secret, and is not what this is for. Nor does it help against a wrong byte in memory, or against damage that hits the right sum and the bytes at once in a way that fits.

**What it costs** (measured, CPU time in us, the best of eight runs of each program by turns, and in brackets the median):

| | without the sums | with them | with them, and no index checks in `Sum::add` |
|---|---|---|---|
| a record from a file | 5.9 (7.9) | 5.1 (8.3) | 4.1 (6.4) |
| the nodes on the way to it, from a file | 39 (45) | 40 (47) | 28 (36) |
| a record from the log | 0.98 (1.40) | 1.29 (1.60) | 0.95 (1.30) |
| `submit` | 6.5 (9.5) | 7.7 (10.5) | 5.9 (9.5) |

The second column is rustc's code, which checks four indices for each word of a sum. The third is the same code without these checks. **Rattle leaves out a check that is proved**, so that is what the proof of `Sum::add` is worth: more than
the sums cost. A file has 16 bytes more for each record.

What a reader sees: `ReadError::Failed` for just what was hit, and everything else as before. Damage in a page of keys hits the 60 to 90 keys in it, and any list that passes them. The owner hears of each place once, through `Options::report`, and of
at most 1,000 until the next start. **"Not there" is an answer too**: if a page of digests can't be read, or an account's file says that something of it was lost, then asking for a digest that isn't found gives `Failed`.

**What isn't there at all has no place, so the owner hears its CID.** If a walk of the repo needs a block that the account doesn't have, or its tree and its records by key differ, that is `Failed`, and `Options::report` gets the
account's number and the block's CID, or the record's key: once for each, however often somebody asks. An export finds that, and `block(cid)` on its way from the root. A search that is `Cold` anywhere says nothing, as it hasn't looked
everywhere. `blocks()` answers `Missing` and tells nobody, since an import asks it for blocks that needn't be there: the server knows which of them it needs, and says so.

**What the owner can do.** If a file was hit, the same file from a backup puts it right: files never change, so one of the same name is the same. `diamondback restore` into another folder has it. "Writing one, safe at every step" says how long the housekeeper waits for it. If a block isn't
there although every file can be read, the store or its caller has left it out, and the same files won't help: only a backup from before that has the whole repo. Until then its records can still be read one by one and in lists, and what
needs the missing block fails: exports, and commits whose way leads through it.

**Damage isn't washed out by a copy.** The housekeeper checks what it copies like every reader. If a value can't be read, the account's next file has the key with a sum that nothing fits, so that asking for it goes on giving `Failed`,
and an older record in the base doesn't come back. See "Writing one, safe at every step".

### An event that can't be read

An event stands in the log once. If it can't be read there, nobody can have it, and whoever asks for the events in order can't come past it. If nothing were done, every consumer would stop there, for the 25 hours until it is forgotten. So it holds them up for five minutes, and
then they get what is behind it and hear that something is missing (`Gap::Lost`).

- **It is looked at five times** (losses.rt): when the first consumer has failed there, 10 s, a minute and five minutes after that, and then once more at once, for a disk that fails only now and then. A single look at which it can be read is enough for it to stay.
- **Each look goes over the whole file,** and further until one can be read, also over the next file if there is nothing left of that either. All that couldn't be read at any of the five is given up at once. Otherwise consumers would wait five minutes
  for each of a file's 100,000 events, and as they come from different places, the first that comes may stand anywhere in the damage. It reads a megabyte at a time and leaves the feed and the disk to others in between. What can be read between two damaged ones is given.
- **A disk that is away has lost nothing.** So before each look another event of the log has to be read from the disk, the newest or one of the first three of a file, and the log's mark has to be written and synced. If either fails, consumers wait as before, and five minutes later it's tried again: such a look doesn't count, or it would take
  what can be read for damage and go over the whole log. After the last look it's asked again, for a disk that went away while that went on. It's the mark and not a group, as a write of the log that fails is the end of the store. It doesn't matter
  whether the bytes came and were wrong or the disk gave an error: with the disk there, both are about this place.
- **The feed has what was given up as ranges,** each from one event to another with none between them that can be read, 65,536 of them at most, which take some 2 MB. Two with an event between them that can be read are never made one: the consumer would be told of a loss where there is an event. If there is no more
  room, consumers wait at the first place that has none until it is forgotten, as before, and the owner hears that once. Forgetting takes the ranges along, and whoever comes from before them then hears `Forgotten`.
- **An answer ends in front of a lost place,** and the next one begins with `Lost` and goes on behind it. So `Lost` stands exactly where something is missing, also if it's the first answer that a connection gets. A cached look says it too, as no disk is needed for it. Whoever gets it is always further on afterwards.
- **The owner hears it once,** in one line for all that went together: how many, the first and the last position, and whose they were, ten accounts at most with their DIDs and how many more.

`PassesNone` says for every answer that what is missing in it was hidden, or that the answer says why. That is proved in `Lemmas/Feeds.antt`, for each answer that is what the contract of `Feed::answer` says. What isn't proved: losses.rt, which decides what is lost. It is Rust, and the tests are in `tools/tests/src/lost.rs`.

Its limits:

- **What was given up is noted in memory only.** The next start tries all of it again, and consumers may wait another five minutes. To write it down would be one more kind of row for something that a good disk never does.
- If the damage is behind the last checkpoint, a start has to read it, and refuses, as it always did ("Torn tail or damage?"). A checkpoint comes after six hours at the latest.
- An event whose sum is wrong is read five times, but the kernel may give the same bytes from its memory each time. So if those are wrong and the disk has the right ones, the event is given up all the same. It is still in the log, and the next start of the machine finds it.
- **The five minutes are for a disk that answers at once.** One that takes long to say that it can't read something holds up each look, and nothing is given up before the last one is through. A file of 64 MB with 200,000 small events takes three minutes for a look at 1 ms each, and over an hour at 20 ms.
  The housekeeper does everything else in between, after a second or one read, whichever is longer.
- Places are taken one at a time. If damage in an earlier file is found after that in a later one, it waits for its turn, and so do the consumers there.
- **Nobody tells the consumers what was in it.** They know only that something is missing. For a commit there is a sign: the account's next one names the state before it, and that isn't what they have. For an `#account` event there is none: a relay that missed a deletion or a takedown never hears of
  it again. The second step would be to tell the server which accounts are concerned, and how many events of each, and to have it write a new `#account` and `#sync` for each of them, which say how things are now. That needs a call from the store to the server (`Options`, as `report` is one), a limit for
  how many are written at once, and an answer to what a loss in these new events does. The accounts are in the owner's line already, so for now it can be done by hand.

## Is this block still in the repo?

`block(cid)` serves the public `getBlocks`, and mustn't give what a commit has removed. The files still have it until the next base. No set of
dead digests is kept, and no count of uses. Instead:

- **A record** is in the repo if a key that once pointed to this digest still does. The tables by digest have one entry *for each key* that a record was
  stored under, and each leads to its key. So for each entry: look up the key as it is now, and compare the digest there. The same record
  under two keys has two entries, and lives until both are gone.
- **A node** is in the repo if the walk from the root to its first key passes it, as every node is on the path to the keys beneath it. A node with only a
  left subtree has no key of its own, so the first one below it counts. A node with nothing beneath it exists only as the root of an empty repo, so it is
  compared with the root.
- The commit block is, if it is the head.

It costs 1 or 2 more reads for a record, and one walk for a node. `blocks()`, for walks from the root, skips it.

A client can store one record under 100,000 keys and delete them all, and then each question goes through 100,000 entries until the next base. So a cached view
gives `Cold` after 64 of them, and the search goes on on a worker, where it is about 0.2 s and never in the event loop.

The search goes from the newest copy down, in the log and then in the files. An account that goes back and forth between two states, as with a like that is given and taken back, brings the same nodes each time, thousands of copies of each. The first one that
is looked at is right then, and whether a node is still in the tree is asked once and not for each copy. (The first version collected all copies, oldest first, and such an account's writes got dearer with each one: 0.4 ms at first, and 2.9 ms after some thousand.)

## How long do deleted bytes stay?

With the options as they are by default. A round of the housekeeper is a few minutes and counted as 1 hour.

| What | In its file | In the log | In a checkpoint |
|---|---|---|---|
| values of rows: password hashes, tokens, preferences | **32 h**. The account's top is written again when the segment with the change goes, or before | 32 h after they were written: 25 h of events, 6 h until the segment closes, the round | never |
| keys of rows, and DIDs: handles and emails if they are keys | 32 h | 32 h | **44 h**: they leave the tail within 32, and both kept checkpoints are replaced within 12 more |
| a deleted account's files | gone when the batch is durable | 32 h | 44 h: its DID, its record keys |
| a deleted record | 32 h in a top, **7 days** in a base | 32 h | its key 44 h |

**Backups come on top, and the store has no say in them.** A backup has whatever the store had at any point that can still be restored, so a deleted password hash stays there until that is so of no point from before the deletion or the 32 hours after it. The honest figure for an
operator is *how long backups are kept, and 32 hours* (44 for keys). With crates/backup that is `BACKUP_KEEP` days and a day or so, until it has cleaned up. Everything there is encrypted, so without its key nothing can be read.

**In memory** a row that was read lately stays until 8 MB of others have been read after it, though nobody is given it any more. The process never wrote zeros over what it freed anyway, so whoever can read its memory finds more than this.

From the submit on nothing serves deleted data: not reads, not `getBlocks`, not the firehose, where every event names its account.

Afterwards the bytes are in free blocks of the file system until something overwrites or trims them. That is so with every file, and with SQLite's
free pages, which keep them for longer. A faster way would be to rewrite the log's segments without them. The positions could stay as they are, with
zeros in their place. That is possible at any time with this format and isn't built.

## When the disk is full, or a sync fails

**Full.** Space for the log is taken ahead, so `Full` comes from `submit` before anything has happened. Reads go on. The housekeeper tries every few
seconds to make the next segment, and the store accepts writes again when it succeeds. Until it has tried for the first time the answer is `NotYet`. A failed write of a top or a checkpoint has no effect but
that the log can't be cut.

**A failed `pwrite` or `fdatasync` closes the store for good, and the server exits.** Every ticket that waits gets the error, and every later call `Closed`.
The reasons:

- The sync can't be repeated. Linux marks the pages clean after the error, so a second `fdatasync` succeeds without having written them.
- Memory already contains batches that the disk may not have, and others may have read them.
- One could write the group again, to a new file. That would even be sound, as those are new pages. But it carries on with a drive that has just
  failed, for the sake of avoiding a restart of under a second. Not worth a second path through recovery.

**One mistake of our own closes it the same way.** The feed takes a batch only behind the one before. If `submit` ever told it of one that isn't, a subscriber who is past that place would miss its events and never hear of it. So `Checked::apply` then says
`Log::stop`: nothing more is taken or written, the sync thread hears of it as of a failed write, and it is reported as "the batch at N came too late for its events". For whoever uses the server that is the same as a failed sync: the process ends with status 1, a
request that waits for its write gets no answer, not even an error, and a client can't tell whether it happened, as after any crash. Docker starts the server again (`deploy/common.sh`: five times in the container's life, then somebody has to look).
**If a fault of ours came back at each start, the server would stay down after the fifth**, with the data as they are: a start changes nothing that was synced. An operator then leaves the data folder as it is and copies it, reads the line in `docker logs` that says why, and puts a version without the
fault on the same data (`deploy/build` and `deploy/update`). `docker start` is only another five tries, for a fault that came once.

Nothing is lost by it, as the feed is only memory and the log is right: a start makes the feed from the log, and each subscriber goes on from its cursor and gets all events, with no gap. Nothing is known that makes this happen. `old_events` plants it: every
batch that was called durable is there after the next start, and a subscriber has every event once.

**Opening after a crash.** What the page cache shows may never have reached the disk: after a failed sync the pages count as clean, and after a killed
process they may be unwritten. So a group could be read, given to a consumer, and vanish in a power cut. `posix_fadvise(DONTNEED)` is only advice,
so nothing rests on it. Unless the mark says that the log was at rest at exactly the position where it ends, `open` does this with the last segment:

0. Before anything else: sync the store's folders **and every folder that these are in, up to the root**, as a process that was killed may have left names that the disk doesn't have. If the store's own name isn't
   there after a crash, everything is gone that was called durable. Some folders above can't be synced, as one that we may not read. If the next name is in it already, that has to do, and nobody makes one in it: that is tried before.
1. Read it and run `recover`.
2. Take back what the mark may say. Write the file's header and whole groups to `log/spare`, zeros behind them up to the end, and `fsync`. If there is none, remove `next` and leftovers, which take room, and write to a new file.
3. Rename that over the old name, and `fsync` the directory. Only then go on.

Each page of that file is written, so a sync that succeeds means what it says, whatever the cache knew before. The torn group is gone with the old
file. A crash in between leaves the old file or the new one, with the same groups. It costs up to 64 MB written, so an estimated 0.1 s here and a second on a
spinning disk. The segments before it were synced when the next one began.

**If the log was at rest, a start writes nothing, and reads only what there is.** Nothing was written behind the place that the mark names, so the groups end there, and of the newest file a start reads as much as that and one page more. This page has to be zero: a group that follows would begin just there, and then
somebody has put an older mark beside a newer log, or the other way round. So the whole file is read, and it goes on as after a kill. `next` and leftovers stay for the housekeeper, who replaces them while the server already answers. Of a file that was finished a start reads only the groups too, as the next
one's name says where they end.

**A start needs no room on the disk.** `log/spare` is as large as a segment and full of zeros that were synced, so writing into it takes nothing. The rename frees the
old file, and that is the room for another spare one. The housekeeper makes the spare file before it makes `next`, so a store never goes on to its next segment without
one. Whatever a start that crashed has left in it doesn't matter, as each one writes all of it. The first design had no such file, and rig found what comes of that: it said that the
room of `next` would do, but once `submit` answers `Full` there is no `next` any more, and a server that died then didn't start until somebody had made room.
It costs another 64 MB. Three cases are left in which the store doesn't open and says that there is no room: the server dies on a full disk in the moments between a start and the next
spare file, and something else takes the room that the old file left; `segment_bytes` was changed, so that the spare file is smaller than the last segment; and a file system that
writes no page in its old place, such as btrfs and ZFS, has no room for the new ones. Writing the groups into the old file again would need no spare one, but then a power cut could
tear pages that were synced long ago.

The client whose request failed doesn't know whether it happened. The group may turn out to be whole. The theorem says exactly that: the synced
groups, or those and whole later ones.

## Blobs

They aren't in the store. The server has each in a file of its own beside it, and a row in the account's top says that it's there (crates/server/DESIGN.md, "Blobs").

- A video has up to 100 MB. In the log it would cost three copies (zeros, log, file), and stand in the way of every small commit in its group.
- Serving one is a `sendfile`. Deleting one is an unlink.
- Small blobs would be cheaper inside the top. But uploads are rare beside posts.

## Backups

crates/backup copies a store while it runs, and makes one again of the copy. [Its DESIGN.md](../backup/DESIGN.md) says how, and why that is right. What it needs of the store is in `ship.rt` and `jump.rt`, and rests on what holds here anyway:

- **A copy at L is what a crash at L would leave**, for each L where a durable group ends: the log up to L, a checkpoint from before it, and the files that the index names at L. So to open it is the recovery that the theorem is about. The end of a batch wouldn't do, as a copy that ends inside a group
  loses all of it. `log/mark` isn't in a copy, since it could be above L.
- **What has a name doesn't change**, but for the newest file of the log, which only grows. And no two files of accounts ever have the same name ("Writing one, safe at every step"). So each is copied once: at 79,000 commits a day these are about 2 GB a day (simulated, "Why two files, and not one"), and not all 36 GB each time.
- **The log names a file only when that is whole and synced.** So whoever reads a group can copy what it names, unless it is gone by then.

`Shipping::read_log` gives durable groups from the files of the log, each after a look at its sum. The housekeeper does nothing at all before `Options::copier` lets him (`may_begin`), so whoever finds that these data mustn't go on finds them as they were. The copier hears of an account's new files as soon as they are synced, and then the housekeeper lets the log name them only once they are copied. But he waits for a minute at the most, and not at all when
the tail is at its limit. **A repository that comes as a whole doesn't wait**: whoever sent it would have to, as long as its copy takes, and it is done once it is on this disk, as a post is. So the log can name files that aren't in the copy yet. How long the copy of the log stands still for that, and what it says of the account meanwhile, is for the backup to know (crates/backup/DESIGN.md). So what a lost disk costs is a second or so of writes, and more only after a large file or if the copies come nowhere.

**A copy holds nothing back.** A segment goes when its time has come, whether it was copied or not, as a full disk would be worse than a gap in the copy. `read_log` says so (`Shipped::Gone`), and so does `Shipping::open` of an account's file. Points in front of the gap stay good.

**Older data that are put back go back in the firehose's numbers.** Their log would go on where the copy ends, and give positions a second time that consumers have seen with other events. One that is further on would get `FutureCursor`, and later miss all events up to its cursor without a word. So `jump` makes the log go on at a
position J that is ahead of them all. That is for a folder that no server has open:

| Step | If it is cut off after this step |
|---|---|
| 1. The usual start, up to the log's end | nothing has happened |
| 2. A new file of the log without a group, whose first position is J. J has to be behind the last file's room, or nobody could tell this from a file that lost its end | `settle` removes that file. Until then the store doesn't open, as the file in front of it ends too early |
| 3. A checkpoint of the same state, from which the replay begins at J | `settle` finds it, and then all is done |

After that a start needs what every start needs, the newest checkpoint and the log from there on. Recovery knows nothing of gaps, and no start goes over one. The files in front of it are still read for consumers who are behind. **Until the next checkpoint the one at J is the only one**, and if it's damaged the store doesn't open. Which J is
far enough is in crates/backup/DESIGN.md, "Numbers, and what the network has seen". `jump` refuses one with too few positions behind it (`LAST`).

**Whoever copies an older folder back by hand gets no jump**, and the store can't tell that this happened. A server with a backup notices that its data are older than their copy, and doesn't start. `diamondback renumber` makes the jump for whoever means these data all the same. Without a backup nobody notices, and docs/PUBLIC.md, section 5, says what an operator does.

## What isn't in this version

- `Options::salvage`, which would skip a damaged group ("Torn tail or damage?").
- Erasing deleted bytes from the log at once ("How long do deleted bytes stay?").
- A word to the server when events are lost, so that it can say anew how the accounts are ("An event that can't be read").
- A second thread for the housekeeper's work, if one is ever too slow ("Does the housekeeper keep up?").

## What is proved, and what is tested

The pure part takes and gives bytes and does no IO; "The parts" above says which modules that is. The rest is the shell: `disk`, `linux`, `files`, `log`, `recovery`, `engine`, `housekeeper` and what they use.
All IO goes through one trait, `Disk`, with two implementations: Linux, and a simulated disk for tests that crashes on request.

**The theorem** is `Opens` in `specs/Opening.antt`. Take any life of a store: batches in groups, each group synced before the next one, new files, a checkpoint, and then a crash at any moment, and as many starts as you like that a crash
ended too. Then the next start opens, and what it has is what all batches make, one after the other, up to a certain one: the accounts, whom a DID leads to, the events and which of them are visible. Every batch is among them of which somebody
was told that it's durable, and none is left out in the middle. Once that start has come to its end, a further crash changes nothing of it (`stays`), and one can go on from there (`goes_on`).
antt has checked the proof, and it takes it for any `sum`. `CanBe` shows that its premises can all be true at once.

It joins two halves, each a theorem by itself:

- `SurvivesStarts` in `specs/Writing.antt`, about the log: a crash at any moment, also during a start, leaves all groups that were synced, in their order, and perhaps the one that was being written, whole. A start never takes it for damage, as
  long as the floor isn't above what was synced. `Survives` is the case without such a start, and `Reopens` says that what a start takes is such a log again.
- `Restarts` and `Continues` in `specs/Replay.antt`, about the index: whatever the history, and whenever the images of a checkpoint were taken, a start gives the accounts, DIDs, numbers and events that the history gives, and goes on like it.
  The version that lost a DID is in there too, and is shown to fail.

**What it doesn't say:**

- anything of a record. An account is its number, its DID, and what stands for all else that the index has of it, such as its head and where its records are. What a file in `accounts/` says of a key is what its writer was given, see "A file in `accounts/`". That the housekeeper gives the writer what the account had, all of it, is in no statement;
- anything of locks. That each image of a checkpoint is of one moment, while batches go on, is one of its premises;
- that `recovery.rt` gives the index each batch that the log has, in their order. For the index itself the contracts say what the model does: those of `accounts.rt` for the accounts, their numbers and the DIDs, and those of `apply` in `index.rt` that a batch's
  parts go there one after the other, with none left out, at a start less those that the checkpoint has. Events have theorems of their own, below;
- what a start that a crash ends leaves of the mark and of the checkpoints. Only the log is in it.

**One more:** `Reads` and `ReadsEvent` in `specs/Read.antt`: a read gives the bytes that were written, or nothing. They need that the damage at hand has another sum. How few secrets that fails for is proved beside them (`FewLogged`, `FewKeyed`,
`FewSealed`, `FewEvents`, `FewForged`), from what is known of 2^61 - 1, that it's a prime.

**Written, then read back, for what the log has of an account.** `Applied` in `specs/Content.antt`: the index applies so many batches of the log, one or a million. Then an account's last commit is that of the last word on it. A key that any
of the batches names, be it a record's or a row's, leads to where the last of these has its value: the bytes there are the CID with the block, or the row's value, and the entry has their sum, and a record's has the commit's `rev`. What came
behind it changes nothing of that, as the log only grows. Every other key is as it was. That is about the bytes with the events' positions in them, as
`Log::put` leaves them. A block may stand in an event, so writing the position there could spoil one. `encode` promises that none is there (`apart` in `Written`), and `GivesBackThere` in `specs/Batch.antt` that a start gets the same parts from the
bytes with the positions as `decode` gave before, and that these are what the caller wished. With `Reads` that gives the whole way: whoever asks for a key gets the bytes that the last batch gave it, or an error, and never others, as long as damage has another sum. What one batch does
is `after_all` there, over the parts that `decode` gives; `encode`'s `Grants` ties these to what the caller wished.

**Written, then read, in the program.** `Applied` speaks of a model. `Remembers`, `ReadsWhatWasWritten` and `RecordIsBack` in `specs/Types.antt.later` speak of the index that the program has, and of what a view answers. Take any number of batches that `check` let through
and `apply` took, one behind the other, and between them any calls that make a view, freeze maps, take an image or let old files go. Then whoever makes a view of the state after them and asks it for a key is told where the last batch that named the key put its value, or that
the key is gone, or that the log says nothing of it any more, and then new files were to have it. What came to the account after the view was made changes nothing of that. And whatever `record` in `view.rt` then answers, if it isn't an error, is the commit's `rev` and
the block that the caller gave, behind its CID, as long as other bytes have another sum. `Ready::new`, `check`, `apply`, `show`, `view_in` and `record` each promise their part of it, and the theorems join the promises.

They take for granted what no contract says, as the fields of `Stored`: that the log has the batch's bytes, with the positions filled in, at the place that it gave, and keeps them; that this place is behind a group's header and far from the end of the numbers; and that new
files name a state that was there before them. That the files then have what `files_through` says, and that a view asks them rightly, is tested. The same goes for lists, exports, blocks by their digest, and the rows that `meta` keeps in memory.

**The same for a checkpoint.** `ComesBack`, also there: what `image` takes of an account and what `Account::of` makes of it at the next start answer the same, whoever asks for the last state that the checkpoint saw or a later one: the last commit, each key and each copy. `Start::from` puts each
image there, `Start::apply` does with a batch what `apply` does, less the parts that the checkpoint has already, and `finish` changes nothing. What isn't joined into one theorem is a whole start: the images and all batches behind them.

**The two halves of a crash in one.** `Durable` in `specs/Durable.antt` joins `Opens` and `Applied`: after a crash, and any number of starts that a crash ended too, each account's last commit and each of its keys are what the last word of the batches says that the log
still has, and all that somebody was told are durable are among these. The bytes for them are in the log at that place, with the right sum, and they are in the files that the crash left. It has the premises of both, and one more: that the log has each
batch as `encode` wrote it and `fill_in` filled it in (`IsBatch`). It says nothing of what the housekeeper has moved into `accounts/`.

**A file in `accounts/`, for whoever reads it.** `Finds`, `Lists` and `Names` in `specs/Keys.antt`: a file has its keys in pages, and the fences lead to them, each by a key that comes after all of the page before and not after the first one of its own (`Fits`). If the writer was given the keys in their order, then a lookup finds what it was given for that
key, or nothing if it wasn't given the key; a list from a key on gives each key once, in order, with what stands with it, and a list in reverse those before it; and the place by which an entry by digest names a key leads to that key, however many keys come behind it.
`Leads` says that the bytes of such fences are read as these and as no others, `Parts` that those which `write_fence` cuts are such, and also the whole first keys that an older writer put there, and the contract of `read_header` says the same of the header. `gives-all` in `specs/Lemmas/Copies.antt` is for the entries by digest: a caller that asks again until there is no more has
each entry with these 8 bytes, wherever they are.

No theorem can say what a disk gives. So each answer says what it rests on: these pages came for it, each from its place and with its sum, and if they are the ones that were written, the answer holds (`Rests`). `Answers` draws the conclusion: from a disk that keeps the pages, or damages
them in a way that their sums tell, every answer holds. A damaged page gives an error or the right answer, never another one, as long as the sum tells it.

**No event is lost without a word.** That is `MissesNone` in `specs/Events.antt`: take a subscriber that asks again and again, each time from where the answer before it ended, and that has heard of no gap. It has every event behind the place where it
began, up to where it is, but for those of accounts that are gone. In between anything may happen to the feed that `Ran` lists: batches that come one behind the other, syncs, events that are forgotten, and any number of starts, also after a crash that
undid the last batches, as long as nobody was told that these are durable (`StartsLater`). The other way round, a subscriber gets nothing but durable events whose account isn't gone (`GetsOnly`). `AlwaysTells`, `NeverLate` and `OnlyOnce` are what this
rests on: the feed knows each event that is due, or says that it forgot some; no event comes at a place that a subscriber may have passed; and an account is deleted only once, if every batch is one that `accounts.rt` lets through.

A question can take several looks at the feed, and anything may happen to it in between. `LooksPassNone` says that such a chain passes over no event that is due without a word, and `LooksAreOne` that it counts as one question in what `MissesNone` says. Both rest on
`StaysHidden`: an event that nobody gets, as its account is gone, doesn't come back in any later state. That takes `OnlyOnce`, as a second deletion of the same account would show those events again that stand between the two.

That is about the feed as a model. The contracts in `events.rt` say that the code's feed does the same at each step: `Feed::tell` does what a batch says, or takes nothing and says so if the batch isn't behind the one before; `announce` and `give_up`
are those of the model, `forget` gives up a first part of what is too old and says whether there is more (`Forgets`), and `tidy` drops only deletions that hide nothing any more (`Tidied`); `Feed::first_since` gives what `Begins` says; `Feed::outline` with `Unsynced::synced` and `Feed::again` give the feed that the next start begins with; and `Feed::answer` with `Answer::read` give a subscriber what `Answers` says, whichever of the events have to be read and wherever a read
fails. At a start `again` in `recovery.rt` tells the feed of each batch that the groups have and the outline lacks, at its place in the log, in order and with none left out, or gives an error.

The same map also has to stand a checkpoint, a start and new files. These statements are in `specs/Types.antt.later`, as they speak of the map itself, and are proved in `specs/Lemmas`:

- `Restored`: a checkpoint takes each map's last entry of every key, and every copy. What `Map::again` makes of these at the next start answers like all the maps did, asked from the newest one on, in every state from the last batch on. The
  log needs to keep nothing for it that is in front of the image's `from`;
- `TakesOver`: the files have what every key had at `position`, and `forget` leaves in the map what came later. The map and the files behind it then answer in every later state what the map alone did. `GoesWhole` is the same for the two
  short ways, a map that goes away whole and one that stays as it is;
- `StaysRight`: a map's `from` stays in front of everything that the map leads to, with every batch. So the log may lose what is in front of it;
- `ComesToAll`: who asks `last_copy` again and again, each time in front of the answer before, comes to every block with these first 8 bytes that the state has. So a lookup by CID can't miss one because of another that begins like it;
- `Lists`: a list from a key on, and one below it, have each key once, in their order, with what a lookup of that key gives. Together they have every key, and no other;
- `ReadsBack` and `HeadReadsBack`, these two in `specs/Image.antt`: whoever makes the calls of a checkpoint's `Writer` in their order gets a file from which `read` gives the same images, numbers and position.

**What it rests on** is `Trusted` in `specs/Opening.antt`. Each premise is there by name, with why we believe it and which test fails if it's broken: that was tried, with a fault for each. Three of them are about the world:

- `DiskKeeps` in `specs/Disk.antt`, about the disk: after a crash, a file has what it had at its last sync, up to where a later write begins; and a name that was synced is there. These are the points 1, 2, 3 and 5 of
  "The crash model". `AllowsAny` shows that it says nothing of the bytes from there on.
- `RenameKeeps`, also there: after a crash during a start, the name of the last file leads to the old one or to the new one, and to the new one once the folder is synced.
- `TellsTorn` in `specs/Crash.antt`, about the checksum: nothing passes for a group behind the synced ones but the one that was being written. That is point 4.

The others are about the code: that nobody claims more than was synced, that a checkpoint was taken as `Taken` says and is read back as it was written, that the log still has all that comes behind it, and that each batch means something and was allowed.

**How the code is tied to it.** A contract says what a function returns, in the words of the specs:

| | |
|---|---|
| `sum.rt` | the checksum is the polynomial in `specs/Sum.antt`, whatever pieces the text comes in |
| `group.rt` | `encode`, `read` and `recover` are those of `specs/Log.antt`, byte for byte |
| `walk.rt` | going from file to file gives what `recover_all` gives for all of them. Only a walk to the end makes an `Ended`, and that has the groups and the end that the last file has |
| `pen.rt` | only an `Ended` makes a `Pen`, and only a `Pen` writes. It writes just what `write_of` says, at that place, and it comes back only from a sync that succeeded. Each step is one that `Written` may take |
| `batch.rt`, reads | the sum of a value, of a key and of an event in the log is that of the text in `specs/Read.antt`. `is_whole`, `key` and `event` compare it as `read` and `read_event` do there, and an event comes back only as the log has it |
| `table.rt`, pages | `Pages::add` puts an entry where `added` says, and `Pages::list` and `find` read a page's bytes as the only entries that they can be, or say that they are none. `write_fence` and `Fences::read` do that for the fences, `write_header` and `read_header` for the header, `write_copy` and `read_copies` for the entries by digest. What a writer can make, no reader refuses. The place that `add` gives is the one that `key_of` takes. `Seal::sum` is the sum of `sealed`: the bytes, the file and the place, and `Seal::open` gives a page only if the sum in it is that |
| `files.rt`, reads | `Table::find`, `cursor` with `next` and `skip`, `key_of` and `digests` answer as `Finds`, `Lists`, `Names` and `GivesSome` say, and each answer rests on pages that came with their sum. `block` and `row` give as many bytes as they were asked for, from that place, and `is_whole` says whether bytes have the sum that is asked for. `open` gives a table only if the header is one of a file of that length, and its fences are what the file's bytes say |
| `batch.rt`, `decode` | `specs/Batch.antt` says which bytes are which parts of a batch. Whatever parts the bytes are, `decode` gives those, in their order, and it gives nothing that isn't there |
| `batch.rt`, `encode` | its bytes are such parts, and part for part they say what the caller's batch does, with nothing left out and nothing more: a commit's changes and blocks each name the bytes of just that record or node behind its CID, and have the right sum. The places that it gives for the events are those that `decode` has for them. So what `encode` writes, `decode` reads as the same batch: `GivesBack`. None of the blocks that a commit names is where an event's position will be. `fill_in` writes the positions, just as `filled` says, and with them the bytes still are the same parts: `GivesBackThere`. It may also say `None`, and when it does isn't shown |
| `accounts.rt` | in the words of the index in `specs/Replay.antt`: `step` does to the accounts, the numbers and the DIDs what a batch's part does there, and gives back the account that the part is about, or says that nobody has the number. In a start, `Images::restore` takes an image, `Start::step` leaves out what the checkpoint has already, and `Start::finish` finds whom each DID leads to. What `check` lets through is `Accepted`, for which `Restarts` holds: no DID has two accounts, no number is given twice, and nothing changes or deletes an account that isn't there. It takes for granted what `Keeps` says of the index, and `Lemmas/Always.antt` shows that this always holds |
| `tail.rt` | in the words of `specs/Versions.antt`, where a key has a list of entries, each with the end of its batch: `put` gives the key its entry in every state from the batch's end on, and changes no state before. `get` gives what the key had in the state that is asked for, and `last_written` the last batch that wrote it. `take_from` gives the list that `Lists` speaks of, `newest` and `copies` what a checkpoint takes, and `again` puts an image's entries in one after the other, and says where the last batch in it ends. `forget` leaves just what came behind a position, and says from where the log is still needed, or that it isn't. `last_copy` gives the last block in front of a place, if there is one |
| `apply.rt` | `commit` and `row` do to a map what `after_changes`, `copies_of_blocks` and `after_row` in `specs/Content.antt` do to an account, in every state from the batch's end on, and `head` is that commit |
| `checkpoint.rt` | each call of `Writer` writes what `Calls` in `specs/Image.antt` says of it, and `read` gives what the file's bytes are the images of, or nothing if the sum isn't theirs. `read_head` is the same for the header alone |
| `events.rt` | in the words of `specs/Events.antt`, as said above: what a batch, a sync, a checkpoint and a start do to the feed, and what a subscriber gets for its cursor. An event that is in memory comes with the bytes that `recent` has for its place, and one from the log with what `read` gave. `recent` has only what `tell` was given: each event that the batch says, in their order, with the bytes at the same place in the list |
| `index.rt`, `with_positions` | the bytes that `tell` is given are those that the caller gave, with the position in them. The log has the same bytes there: `SameAsLog` in `specs/Events.antt`. So nobody sees whether an event came from memory or was read |
| `index.rt`, `Start`, and `again` in `recovery.rt` | a start tells the feed of each batch of the groups that it's given, less those that the outline has, one behind the other, as `decode` has them. To the accounts it does what `DoesAgain` says: all parts that are news, in their order |
| `index.rt`, `Ready` and `check` | a `Ready` has the caller's batch, and parts that say what it wishes (`IsReady`), in the log too, wherever the batch is put. `check` lets it through only if what it changes is there (`FindsAll`), if each row that the caller expects is as he read it (`IsAsRead`), and if each commit follows on the last one and has a later `rev` (`FollowsOn`, with `heads.rt`). It changes nothing that anybody can see |
| `index.rt`, `apply` | the accounts say afterwards what `Applies` says: every part of the batch, one after the other, each to the account that it names, with the batch's own start and end. After an error nothing has happened. `show` gives a view just what the accounts say, and `freeze`, `go_to`, `let_go`, `reserve` and `image` change nothing of that |
| `shared.rt` | an account's map is behind a lock, and its one writer and each of its readers have an end of it. A reader's end answers for the state that it was made for, whatever was written since. A writer who would change such a state isn't let through: `MayWrite` |
| `tails.rt` | all maps of an account together: a commit and a row do to them what `specs/Content.antt` says of the account, `get` asks the newest one first, `forget` leaves what new files don't have, and `image` takes what a checkpoint needs, the oldest first |
| `view.rt`, `find_in_log`, `record` and what fetches a value | what the log says of a key is what the view's maps say of it (`log_says`). `record` gives the block whose place that is, with its `rev`, or an error. The bytes have the sum that memory has for them, and are as many as it says |
| `log.rt`, places | where a batch stands is counted by `place`, `behind` and `room_of`, for whoever submits it and for a start. They count as `history` in `specs/Opening.antt` does, and `Places` says that the batch is what the log has there |
| `Synced` | a position that was synced has a type of its own, and a floor has to be one. It comes from a pen, or from a mark or a checkpoint into which one was written |

**What no contract says**, so that it is only read and tested:

- that a `write` with a `sync` behind it, or a `rename` with a sync of the folder, is what `DiskKeeps` speaks of. In `pen.rt` these are five lines;
- that the bytes given to a walk are those of the right files, in order: `recovery.rt` lists them, and a file in the wrong place doesn't fit onto the one before;
- that a finished file has only zeros behind its groups, for which `zeros-tell` proves `TellsTorn`: `log/next` is filled with them and synced before it gets its name;
- that `checkpoints.rt` makes the calls of a `Writer` in their order and gives `read` the whole file. `disk.rt`'s `write` promises nothing, so nothing can be said there. That a checkpoint's sum tells a damaged file is the premise that
  `Reads` has too, and isn't counted for it. The mark: the contracts of `segment.rt` say that it is read back as it was written;
- that a checkpoint has fewer than 2^32 keys and as many copies for one account, and accounts and numbers together. The file counts them in 4 bytes, and `ImageWritable` asks for it. Nothing checks it but the memory: so many need about 96
  GB, and the limit of the tail is 256 MB;
- that `recovery.rt` gives `Start` the batches in the log's order. A start lost the way from a DID to its account while the first theorem was proved, and `Restarts` came from that;
- that the group which `Log::put` adds a batch to is the one that `Queue::place` found for it, and that the thread writes just these groups: a queue is behind a lock. The bytes themselves are what `fill_in` promises, as `put` calls it, and `Ready` promises that the
  places it is called with are those that `encode` gave. That a position fits into 8 bytes is looked at while the server runs: the sum in front of the call ends the process if it doesn't;
- of a view, what comes after the log's maps: that it asks the top and then the base, that `scan` and `Merged` put maps and files together in the order of their keys, that a block is found by its digest, and that `meta` keeps a row under the place that it came from. And that what `log.read` gives
  is what `log.add` wrote there: the bytes have the right sum, and nothing says more;
- that the new files have what `TakesOver` asks for: the state at `position`, whole. **With `load` they don't, and shouldn't**: its top has the state that the account gets, and no batch in the log has ever said that. `ReadsWhatWasWritten` still says what the log answers for a key, and that the files answer for the
  others. But what `files_through` says of these files isn't true for an account that had a repository by `load`, until the log names the key again. That these files have what the caller gave is tested, and in no theorem;
- that a `files` part with a top older than the last load is refused (`renewed` in `index.rt`), and that `submit` sees every row that was written since the top was begun;
- of the files in `accounts/`, these:
  - **what `files.rt`'s `Writer` puts into the file**. It calls `Pages::add`, `write_fence`, `write_copy` and `write_header`, whose contracts say what the bytes are, but `disk.rt`'s `write` promises nothing, so nothing can be said of what stands in the file. The tests read
    back what it wrote, and have a file that another program made;
  - **that the pages an answer rests on are those that came from the disk in this run, if the disk is Linux's.** `gave` in `disk.rt` is what a disk promises of a read, and `LinuxFile` promises nothing, since the library's contract for `read_exact_at` doesn't. For such a `gave` alone `Rests`
    says nothing: there are always other bytes with the right sum that it could name. What helps is that `Table` is written and proved for every disk, with any `gave`, and can't know which one it has. So the contracts hold as well for a disk that says exactly what it gave. That Linux's
    `read` gives what is in the file is the first line of "What it rests on", as before;
  - `pieces`, which has the sums of the CAR for a download. It goes through its loop with `chunks` and `enumerate`, and the library's contracts for these two together were too much for the prover. What it calls has contracts, `piece_page` and `piece_sum`;
- of the size that a map in `tail.rt` says it has: `size` gives the field, and no contract says that the field is right. It is what decides when a file is written, so a wrong one costs memory or time, and no data;
- of the events, these, and each could lose one without a word, or show one too early:
  - **that `Checked::apply` in `index.rt` tells the feed of what it put into the log**: this batch, at the place that `Log::add` gave, with the bytes that belong to its events. The feed is behind a lock, see below. Two mistakes
    can't happen unseen: `apply` has to give back a `Told`, which only `Feed::tell` makes, so without the call it doesn't compile; and a wrong order closes the store when it happens (see "When the disk is full, or a sync fails"). That what is told is this
    batch, whole, only a reader and the tests see. So whoever changes that function has to look at it, as nobody else does;
  - that `engine.rt` announces each `Synced` that the log gives, and nothing else. The type says that it was synced, and not that it's the last one;
  - that `events_after` goes on with the `Cursor` that a look gave, until one gives an answer. The chain that it makes is that of `Looks`, and nothing says so of the code. The same for the housekeeper, who calls `forget` until there is no more: if he stopped too early,
    events would stay for longer;
  - that `events_after` asks the feed and takes the log's files under one lock, and gives `Answer::read` a `read` that reads the note it is given. That a read gives the event at that place or nothing is in the contract of `event` in `batch.rt`;
  - that `open` in `recovery.rt` calls `again` for every file from the checkpoint on, in order, and announces the feed only after the last one;
  - that `make_first` there asks `first_position` with the clock's time. `BeginsBehind` holds for what that gives;
  - what `last_event` gives. The feed's `last` isn't in the model;
- that `check` refuses only what it has to. Its contract says what it lets through;
- of backups anything. A jump is no step of a life in `Opens`, so of a start after one that theorem says nothing. That a copy is what a crash would leave is an argument, and `copies` tests it.

**What is behind a lock.** A plain `Mutex` promises only the invariants of the type in it. `KeyedMutex` in Rattle's std also keeps a key of the value, and with an `Element` of `core::algebra`, which takes no room, whoever owns the other half knows what is behind the lock. An account's maps
are behind such locks (`shared.rt`), which is why a view can say what they had when it was made. The feed, the log's queue and the index itself are behind plain ones. For the index that is enough: whoever locks it has a `&mut` of it, and the contracts say what a call does to
that. That nobody changes it between two of them but by such a call is what the lock is for, and no theorem here says it.

**What the types say.** Some orders were only read before, and now another module's code doesn't compile with a wrong one, neither for Rattle nor for rustc. 15 wrong ones were tried with both, and one that is right:

- `index.rt` can make an account, delete one or find the one that a part changes only through `step`, and at a start only through a `step` that asks first whether the checkpoint has the part already. `freeze` is the one other place that gets to an account,
  and it changes nothing that a reader could see;
- a start is `Images`, then `Start`, then `Accounts`. No image comes after the log has begun, no DID is looked up and no number is given before `finish`, and `finish` gives nothing if the log speaks of an account that nobody made;
- a batch is applied only by what `check` gave for it. That holds the index and the batch, so nothing changes in between, and no other batch comes in its place. The batch has its bytes and the parts that `decode` gives for them, and `apply` itself puts the
  bytes into the log, so what happens now is what the log says, but for the events' positions that `Log::put` fills in;
- a batch that `Checked::apply` put into the log is done only with a `Told`, which only `Feed::tell` makes. So the call can't be forgotten, and without it a batch's events would be lost;
- a checkpoint's outline is `Unsynced` until the log is synced up to its end, and only an `Outline` can be written. A start that read one of a moment that a crash undid would take new batches for ones that it has, and nobody would hear of their events.

**How far the compiler is with that.** `tools/rattle/prove.py store --final` proves the crate as a library. It takes the crates below at what their contracts say, and the standard library too. What it
shows depends on the function:

| | |
|---|---|
| 341 have a contract: 285 in the modules in the Rattle dialect, and 56 outside them, of which 21 in `index`, 18 in `files` and 10 in `view` | they do what it says, and for nearly all of them that is what they return: see the list above. `node` has only what a caller needs to stay inside of its numbers and indexes |
| 66 more in the modules in the Rattle dialect | no number overflows and no index is out of range, whatever bytes they get, and each that is `#[total]` ends. What they return isn't said. 23 of them only print a value for whoever looks for a mistake. `Map::forget` has a contract, but can't be `#[total]`, as the library doesn't promise that `retain` ends |
| 479 in the modules in the Rust dialect | much less: what `unsafe` code needs is there, and so is what the functions that they call ask for. An overflow or a wrong index isn't ruled out there. It panics |

**Planted bugs.** The prover refused each of more than 400 bugs, which were planted in functions with a contract, or in ones of `table`, `checkpoint` and `events` with a number, an index or a loop to get wrong. That alone says little: of 36 changes that do no harm it refused 19 too. An answer in `proofs/` names the steps of
the code, and doesn't fit any more when one is another. So a bug counts as caught by a contract only if the function's own contract is false with it, for values that show it, and what the tests notice is counted apart. `tools/contracts/` has the contracts of `accounts.rt` and `events.rt` in Rust for that, and
`tools/build.py WORK test -p store --release` asks them for many small states.

| | planted | their contract is false, for values that were found | the store's tests failed |
|---|---|---|---|
| `accounts.rt` | 65 | 64. `check` may refuse more than it has to, so its contract doesn't see that it refuses a batch that makes an account and deletes it | 64, and the last one with a new test |
| `index.rt`, which had no contracts then | 8 | | 6, and the other two with new tests |
| `batch.rt`, `decode` and what it calls | 39 | not tried | 35, and the other four with new tests |
| `batch.rt`, `encode` and what it calls | 54 | not tried | 53, and the last one with a new test |

For the other 248, which came before that rule, no values were looked for. **A sample of 20 of them** was looked at later, so this says something of those 20 and not of the others. The lists of that time, 249 lines, were sorted by file, function, old and new
text and shuffled by Python's `random.Random(20261219)`, and the first 20 were taken. They are in `tools/planted/sample.py`, each with a value or with the reason why there is none:

- with 14 the function's contract is false. Four more break what the prover asks of every function, whatever its contract says: one never ends, one divides by zero, one takes a number below 0, and `read_header` without its check panics if there are too few bytes. Two are no bugs;
- the store's tests failed with 13, and with two more there is a new test. With one they never end. They don't notice the two that are no bugs, `read_header`, which nobody calls with other than `HEADER` bytes, and that `Synced::nothing` is 1, as no position is that low.

Of the eight that only a new test notices, three can't come about in the server, as far as reading tells:

- `find` in `batch.rt` takes a block with the right bytes and another CID. Every block of a batch that the server makes has the same codec, so the same bytes have the same CID;
- `restore` in `accounts.rt` takes an image's own number for the next one, and not one more. A checkpoint takes the outline after the images, so its next number is above all of theirs;
- a deletion at a start hides the account's events only if the account is there. For the same reason the outline has each deletion that an image is missing for.

One could: if `index.rt` forgets how far an image has seen, the replay makes an account again that was made while the checkpoint was written, and the memory that its map takes counts twice from then on.

**Of the contracts that came after these** (tables in `tools/planted/`). "By name only" says nothing about the bug, as the prover refused it because a goal is called something else now:

| | planted | refused because a goal is false | by name only | the store's tests failed |
|---|---|---|---|---|
| `table.rt` and `files.rt`, pages, fences, header | 60 | 51 | 9 | all, after three new tests |
| `table.rt` and `files.rt`, entries by digest | 29 | 25 | 4 | 20, and the other nine with new tests |
| `tail.rt` and `apply.rt` | 67 | 65 | 2, where a lemma of the proof didn't fit any more | 43 of the first 64, and the others with new tests |
| `batch.rt`, `encode`, `fill_in` and what they call | 25 | 16 | 9 | 23, and the other two with new tests |
| `shared.rt` | 29 | 27, of which 3 in a proof | 2 | all |
| `shared.rt`, what only the proofs keep | 21 | 16, of which 1 in a proof | 5, of which 2 came to no goal | none can, as nothing of it runs |
| `tails.rt` | 45 | 35 | 10 | 44. The last one gives a view a later moment than its state, which only the proofs keep |
| `index.rt`, `heads.rt`, `view.rt`, and `view_in` and `check` | 58 | 50, of which 10 in a proof | 8 | 48, and three more with two new tests. The other seven are named below |
| `events.rt`, and what its proofs need of `segment.rt` and `pen.rt` | 158 | 107 | 30 | 114 |
| what calls it, from the replay to the housekeeper, mostly without contracts (`events_calls.py`) | 62 | | | 56 |
| `losses.rt`, and what it needs of `engine.rt`, without contracts | 59 | | | 47 |

"In a proof" says that the prover stopped at a step inside of the function's answer, as what the code had made was something else there. No bug of the rows above `events.rt` passed. Three of those in `tail.rt` can't come about in a log, and only the contracts and the tests of a single map say that they are bugs: a block that begins where a batch ends, which is always a header's place, and a place behind 2^64 bytes.
Seven of the row of `index.rt` do no harm in the store as it is, so none of its tests can notice them. Two take a guard away, `max` in `go_to` and the first question in `Checked::apply`: whoever calls them holds the index's lock and comes with a place
that the log gave just then. The other five are about a start: `apply` without its question whether a batch comes too early, `apply` that takes a batch's start for its end, or leaves out one that begins just where the checkpoint ends, `from` that says that the checkpoint ends at 0, and
`finish` without `max`. A header stands between a checkpoint's end and the next batch, `finish` sets the end anew, the log's end isn't before its last batch, and what `from` says there is only asked for events, which the index does nothing with. The tests of the
contracts in `tools/contracts/index.rs` notice four of these five, and only the prover that a checkpoint's end is 0. One is left that no test notices and that the prover refused by name only: `Checked::apply` without its question. Its contract asks for
`applied ≤ start`, which nothing gives then, but that was read and not shown.

Three needed a new test. With the first, `follow` takes a commit that has the rev of the one before it. With the second it remembers only the first of an account's commits in a batch, so a third one is refused. With the last, a start gives the map from a
checkpoint a wrong end, and if files were being written when the checkpoint was made, the store loses the block of a commit without a record. The prover had refused all three by a goal.

Five more, all about `size`, are in `tools/planted/tail_unsaid.py`: no contract speaks of these, and the tests notice them. Five of `tails.rt` are in `tails_unsaid.py`, also about sizes, and about what the housekeeper asks for. `told.py` has eight about what the owner hears of a damaged repo, for the tests alone.

**In `events.rt`** the bugs were tried a third way: `tools/contracts/events.rs` has the contracts in Rust and looks for values. It found some for 125 of the 158, and for ten more, in `first_position`, `Pen::left` and `tell`, the numbers in the contract say which. 21 bugs passed the prover. Each time that is because the
contract doesn't speak of it, or there is none. With 13 of them the contract in Rust is false, as those of `lose`, `tidy_lost`, `tidy`, `forget` and `room_for_lost` say more than the ones that are proved:

- what `last_event` gives (three bugs), and how many ranges have room (two). The tests notice all of these;
- which ranges `lose` and `tidy_lost` add and take away, and which deletions `tidy` looks at. The contracts say only that nothing else changes. The tests fail with eight of these eleven. With two the housekeeper never comes to an end, and the tests don't either: `tidy`
  begins with the first account each time, or `tidy_lost` says each time that there is more. One isn't noticed: `lose` counts only the ranges that are there already, but `losses.rt` never gives it more than there is room for;
- how many events stay in memory and that they are taken from there (three), and how many a round of the housekeeper forgets (two). None of the tests below notices these. Nobody gets anything else, only later or from the disk.

With two more the contract is true too, and only a name in the proof is gone: `first_since` looks at more notes in one go than it should, which the tests notice, and `forget` says that there is more to forget when there isn't, which costs a round.

**What isn't noticed** has a comment in the tables with the reason: 36 in `events.rt`, 5 in what calls it and 12 in `losses.rt`. **Not all tests were run with these 53**, only the modules `readers`, `old_events`, `again`, `positions`, `review`, `rows`, `many`, `lives` and `lost` and two tests of `crashes`, and for
`losses.rt` only `lost` and `readers`. Another one, in `Shared::outline`, was among them until the whole suite ran with it: `crashes::a_group_that_was_synced_is_gone` notices it, though its reason had said that it can't come about. So the others may be noticed too, and the reasons are from reading. By them most can't come about: no event stands where a group starts, no two events stand one byte apart, and positions begin far above 1. Others are only slower. These a server could bring about:

- after a start, somebody is told that events are missing where only some of a deleted account are, or it hears that of events which are there until the next round of the housekeeper. Both contracts are false then;
- events are forgotten a millisecond early. If `last_older` does it, its contract is false. `forget_events` in `engine.rt`, which calls it, has none;
- a server where nothing happens begins one more file of the log after a start, or one fewer, and the owner isn't told a second time that there is no room for more lost ranges. No contract speaks of these.

With 9 bugs the tests never end, and those aren't counted as noticed: a loop inside of the store has no bound, as the tests' own have.

Beside them, 152 changes that do no harm: 39 for the pages (16 proved as they are, 13 refused by name only, 10 because a proof was too narrow), 22 for the entries by digest (12, 6, 4), 33 for `tail.rt` and `apply.rt` (26, 6, 1), 18 for `batch.rt` (8, 7, 3) and 40 for `events.rt` and what calls it (27, 9, 4). So 63 of 152 were
refused though nothing was wrong. A refusal alone says little, and each needs a look at the goal.
Then 60 for the locks and the way from a write to a read: 32 proved as they are, 25 refused by name only, 3 because a proof was too narrow. (Of the 18
in `shared.rt` only one had passed before `plant.py` tried again, without the others, what an error elsewhere in the module had hidden.)

Before `table`, `checkpoint`, `events`, `batch`, `node` and `tail` had what the prover needed, it refused 48 of their functions. They were read then, to see whether bytes from outside or a damaged file could make a number overflow or an index
go wrong, and no way was found: each length is compared with the bytes that are left, and what they get from a file has had its sum checked. That was a reading, not a proof, and nobody else has checked it. Since then the
prover has shown the same of these functions, with some of them changed a little.

Next would come: a new base and top have what every key had at their position.

**Tests**, under rustc, in `tools/tests`:

| | |
|---|---|
| `folders` | a first start in folders that aren't there yet, cut off at each operation, and then a power cut. The spare file: a crash at each operation that makes it, and then a start without any room |
| `copies` | a copy that is made while the store lives, late, or with some of it failing: at each point it opens as the store was then, with the same files. Then the log jumps ahead, cut off at any step, and the life goes on with the next copy |
| `group` | `group.rt` against its spec written out in Rust; every length and every changed byte of small logs |
| `sim` | a disk in memory that crashes, tears, reorders, fails and is full, and tests of that disk |
| `crashes`, `model`, `world` | the whole store on that disk against a model: a crash, a failure and a full disk at every operation, a start that crashes |
| `review`, histories | any history with crashes, with the housekeeper at work in half of them |
| `review`, single orders | what comes while a checkpoint or an account's files are written, and a start after it: a DID made again, an account made in between, a commit without a record |
| `house`, `policy`, `keeper`, `checkpoint` | the housekeeper over weeks of a clock that the test moves, and its parts |
| `accounts` | the rules for accounts, their numbers and DIDs written down once more, one part of a batch after the other, against random batches; a start from images of different times against the history without one |
| `old_events`, `readers` | events that a start brings back, and readers that are behind: each has every event that it can have, once, or is told of a gap |
| `files`, `node`, `batch`, `tail`, `sum`, `limits` | the formats, damaged bytes, many equal digest prefixes, the largest groups |
| `aside` | what a large file's writer puts on the disk comes back in order and whole |
| `positions` | an event's position, written at any place of it, never changes a block that a commit names |
| `lives` | a host that lost its data and starts anew, and relays that still have a cursor from before; files from two times |
| `revs` | records with the bytes of a node of the same tree that come and go, with one batch, several, files, a start or a checkpoint between any two commits: every block, and what came after each rev |
| `names` | an attempt that came to nothing, and a crash in the middle of one: the next file has another name |
| `waits` | a clock that is set while the housekeeper waits, or after he has waited; who needs the log's next file wakes him |
| `lost` | events that can't be read any more: who hears of it and when, a disk that is away, slow or full or that comes and goes, damage that goes away again, and more than there is room for |
| `shared`, `tails` | a reader's end gives what a copy of the map gives that was made then, whatever is written since, also by another thread; all maps of an account beside the plain ones that it had before, with new files, checkpoints and views in any order |
| `heads` | several commits of one account in one batch, each of which has to follow the one before it, and wrong ones that a batch may not have |
| `many`, `rows` | lists, exports and rows give what single reads give, for every layout and every old view, with one value damaged and with a read that fails |
| `nodes` | nodes that stay in memory after a commit has made them or a write has read them |
| `again` | an account that goes back and forth: what is read doesn't get dearer |
| `review`, one changed bit | 3,000 bits, anywhere in a base, a top, a checkpoint, the mark or the log, and then every kind of question: no answer is wrong |
| `bin/kill` | real files and threads: a writer is killed again and again, and what it was told is there afterwards |
| `bin/bench`, `bin/start`, `bin/load`, `bin/import` | what a commit, a start and a whole repo in one batch cost, and whether the housekeeper keeps up |
| `busy.py`, with both compilers | what a record and an export cost several threads that read one account, and what if somebody writes to it all the time |
| `bin/hose`, `bin/submit` | what a commit costs with 100 consumers that wait for it, and one that is behind and catches up; what `submit` costs whoever calls it |
| `bin/crowd` | how long `submit` waits while consumers ask from before many events that nobody gets |

**With small limits of its own** the store runs the same tests once more (`STORE_LIMITS=small`, `tools/build.py` and `tools/small_limits.py`). `Options` make the log, the memory and the bases small, but what one sheaf of pages, one run of a sort, one look at the events or one read has is built in,
and a small store never comes to the second of them.

**Each run throws new dice.** Every test with random histories has the seeds that it always has, and a quarter as many that nobody has tried before (`seeds` in `tools/tests/src/lib.rs`). If one fails it says with which, and `STORE_SEED=n` has that one again. `STORE_NEW=n` tries
more of them, and `STORE_RUNS=n` more or fewer of the known ones. With threads a seed doesn't decide everything, so there it may take several tries. Known seeds alone are known histories: the two faults that this found in the store, a wait that went by the clock and a node with the rev of a record, had
been there all the time. Of 13,600 new seeds of `crashes` 18 failed then: 13 by the first one, 3 by the second, and 2 by mistakes of the tests. Since then the random batches go back to earlier states more often, and one seed in eight finds the second one if it is planted again.

The tests were tried with faults planted in the code, more than 100 of them, and new tests written for those that nobody noticed. What is left unnoticed is harmless, as far as reading tells: a second guard behind another one, a bound that may be one off, or work that is
done twice. The last one was an export that doesn't check the sums of nodes that it reads together from the log, since a whole export compares each node with the records' keys and CIDs too. A fault that makes a test go on for ever has to fail it, so every loop over
events or an export has a bound, and planted faults run under `tools/limited`.

### What a relay gets when it catches up: not proved

`export(since)` gives every block that came in after `since` (contract 14 of `view`). Only tests say that, and they do find it when it isn't so: one gave a node the `rev` of a record that had the same bytes, and then the walk left out what stands below. A theorem would be worth its while, and takes some weeks.
For whoever wants to begin, the argument:

1. A commit's `new_nodes` are the nodes that its tree has and the one before hadn't. A node's `rev` is that of the last commit that brought it.
2. So a node whose `rev` isn't above `since` was in the tree at `since`: if it had gone and come back later, that commit would have brought it again.
3. A node has the CIDs of all below it. So all below such a node was there too, and the walk may leave it out.
4. A record's `rev` is that of the last commit that wrote its key. If it isn't above `since`, the key had this record then.

What is there for it: `Tree::finish` in crates/mst has a contract for 1, that it gives the nodes that were added. `apply` and `Tails` have them for what one map says of a key after a batch, and `Table` for what a file says of a key (`Finds`) and that it has every entry by digest (`gives-all`).

What is missing, from below:

- that the caller hands on just what `finish` gave, which is in crates/repo and the server;
- **that a block found by its digest has the `rev` of the node**, and not that of a record with the same bytes. `View::search` goes through the maps, the top and the base, and has no contract. Contracts about a key exist for the maps, and none about a digest across all of them;
- that a view puts maps, top and base together rightly, also for a scan. That is open for all reads and not only here (above, "of a view, what comes after the log's maps");
- that the housekeeper keeps each `rev` when he writes a new top or base (`pair.rt`, `TakesOver`);
- the walk itself. export.rt is in the Rust dialect and has no contract. What it leaves out by 2 and 3 is one `if`, and what it does about records that have several keys, and about reads that have to come again, is most of the rest.

The third is the largest part, and it would say something of every other read too. So it is the place to begin.

## Measured

`bin/bench`, rustc's release build, 500 accounts with 1,000 records of 320 bytes each, 2,000 creates of one record, three runs. Everything is CPU time of the whole process, user and kernel together, at nice 19 on a busy machine. The machine's
load moves these by a third from run to run. Whoever submits is one thread, as in the server. The tree's work and the signature aren't in the first table.

**A commit:**

| | CPU | bytes written to the log |
|---|---|---|
| 1 submitter, who waits for each | 70 to 115 us, of which the kernel 35 to 70 | 4,096 |
| 32 that wait at once | **20 to 30 us** | 2,900 to 3,800 |
| `submit` alone | 7 to 12 us | |

An event has 3,268 bytes here, and the group of a single create fits into 4 KB. With 10,000 records in the repo it takes 8. **Each byte of the log is written twice**, as a new segment is filled with zeros and synced before it is used, so that a sync has no
sizes to write: for these 2,000 commits one new segment of 64 MB. It's sequential, and costs no CPU to speak of.

**Afterwards, for an account:**

| | CPU | its size |
|---|---|---|
| its first base, 1,000 records | 7.9 to 9.6 ms | 539 KB |
| a new top after 20 more commits | 0.8 to 1.0 ms | 15 KB |

So with 20 commits to an account between two of its tops, a commit costs 40 to 50 us more later on, and 0.8 KB. An account with one commit a day pays for a whole top each time, but that has only what is new since the base.

**Reads and a whole create:**

| | CPU |
|---|---|
| a record from a file, and with it the view | 5 to 7 us |
| from the log | 1.1 to 1.5 us |
| the nodes on the way to a record, from a file | 34 to 41 us |
| from the log | 7 to 11 us |
| **a create as the server does it**: view, the tree's nodes from the log, the new tree, `submit`; no signature | 24 to 40 us |

**Several readers of one busy account** (`tools/busy.py`, 5,000 records in the log, on a machine that had 50 other programs running). CPU time of one reader for one read, the least of 80 rounds and in brackets the middle one. "Before" is the store without
`shared.rt` and `tails.rt`, whose maps were behind a plain `Mutex`:

| | rustc, before | after | Rattle, before | after |
|---|---|---|---|---|
| a record, and with it the view, one reader | 1.20 (1.73) us | 1.31 (2.00) | 1.06 (1.64) | 1.14 (1.71) |
| four at once | 1.32 (2.14) | 1.54 (2.04) | 1.84 (2.69) | 1.68 (2.54) |
| four, beside somebody who writes to it | 1.70 (2.09) | 1.69 (2.01) | 1.83 (2.58) | 1.94 (2.71) |
| an export, one reader | 3.75 (5.44) ms | 3.70 (5.80) | 2.99 (4.33) | 2.79 (4.26) |
| four at once | 5.41 (6.10) | 5.02 (6.21) | 3.17 (4.76) | 4.15 (4.67) |
| four, beside somebody who writes to it | 11.2 (13.9) | 9.8 (13.3) | 7.7 (9.1) | 8.0 (9.4) |

So the locks that the proofs can speak of cost a reader about 0.1 us for a record, and nothing that can be seen here for an export. By the clock four readers of a record take 2.9 to 3.6 us in the middle, before and after.
A commit, a start and the memory cost the same as before (`bin/bench` and `bin/start`, four runs of each in turns, the least): `submit` 7.2 us and 7.4, a create with the tree from the store 31.6 and 30.1, a start with 5,000 accounts and 30,000 commits in the log 0.29 s of
CPU and 115 MB, both times.

**A whole repo in one batch**, as an import writes it (`bin/import`; the event doesn't contain the records). The state's lock is held while the maps take the batch in, and so long nobody else gets a view or can submit:

| | in the log | `submit` | others wait at most | housekeeper, afterwards |
|---|---|---|---|---|
| 20,000 records of 200 bytes, as many rows, 5,222 nodes | 10 MB | 0.1 s, 80 ms of CPU | 42 ms | 0.3 s of CPU |
| 60,000 of each, 15,974 nodes | 30 MB | 0.2 to 0.4 s, 170 to 290 ms of CPU | 120 to 130 ms, once 263 | 0.6 s of CPU |

More than about 60,000 such records with a row each don't fit: a batch takes at most 32 MB, and each record costs about 100 bytes beside its own, with its key, its CID and its places. A larger one comes by `load`.

**The firehose** (`bin/hose`, 100 repos, creates of one record as above, each durable before the next one). All consumers are one thread there, so waking a thread for each and the sockets aren't in it:

| | CPU |
|---|---|
| a commit that nobody waits for | 70 us |
| with 100 consumers, who all ask, get its event, and ask again | 97 us |
| the event that just came | 0.1 us |
| that there is nothing new | 0.03 us |
| 36,101 events, for one who has none of them. The last 32 MB are in memory, and the others are read from the log's files, which the page cache has | 63 ms, so 1.7 us each |

`Feed::tell` looks at each batch whether it's the next one, and `Feed::again` and `tell` at each event's place. That costs nothing one could see: with the store as it was before that and after, 8 rounds of each in an order by chance, a commit with 100 consumers took 97 us before and
96 us after, and `submit` alone (`bin/submit`, 24 runs of each) 10.3 us (6.8 to 13.0) and 9.1 us (5.6 to 15.0).

Lists, rows and exports are under "Reads that are joined", the sums under "Damage", the start under "Start and memory", and the housekeeper's pace under "Does the housekeeper keep up?".
Rattle's own build isn't measured here. The server's figures, with both compilers, are in docs/PERFORMANCE.md.
