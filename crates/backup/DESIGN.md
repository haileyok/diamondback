# Backups

While the server runs, a copy of all that it keeps goes to a folder or to an S3-compatible bucket, a second or so behind. `diamondback restore FOLDER` makes a data folder from it again. [docs/BACKUPS.md](../../docs/BACKUPS.md) is for whoever runs a server. This page says how it works, and why it is right.

## In one page

- **A point** is a position L in the log at the end of a group. The copy at L is what a crash at L would have left on the disk: the log up to L, a checkpoint from before it, and the files that the index names at L. So to open it is the recovery that
  `Opens` in the store's specs is about, and nothing new has to be believed.
- **The log goes out as it becomes durable**, once a second if there is something. What isn't in the bucket yet is what a lost disk costs: about a second of writes, and the time that a request takes.
- **An account's files never change once the log names them, and neither does a blob**, so each goes out once. Mostly a file is in the bucket *before* the log names it. If it isn't, that costs a point this one account, and nobody else.
- **Everything is encrypted and authenticated** with a key that isn't there. The names of objects tell positions and times, but no DID, no account and no CID.
- **A restored server looks at the bucket once more before it begins**, and doesn't if that has more by then. Then it jumps ahead in the firehose's numbers, over all that the old one can have given out, and says so to whoever has a number from in between.
- **What the server can't read any more is what a backup is for.** So nothing goes because a list doesn't have it that was made without some account, and nothing that is there is written over by something that isn't as it was written.
- **Two servers can't write into one copy.** Each restore begins a new *life*, the old server hears of it and stops, and a data folder that is older than its copy is refused.

## What is in the bucket

```
claims/1-LIFE-ID                        who writes here: the server's name, and which life it goes on from, and where. 1 is the kind of backup, so that a later program can say that this one is older or newer than it knows
alive/LIFE                              written anew each minute: how far the log is durable, and how far it is here, what can't be read, and the claim once more
log/LIFE/START-END-TIME-SURE            a piece of the log, from one group's start to another's end, all in one file of the log. What somebody was told before SURE is in it or in front of it
index/LIFE/FROM-END-OLDEST-K-N          a checkpoint, in N parts
lists/LIFE/START-END-TIME-BROKEN-K-N    what the state at END needs of `things`. BROKEN: so many accounts couldn't be read as a whole then, and may need more
things/NAME-K-N                         an account's file, or a blob, in parts of 4 MB
```

Numbers are hexadecimal with a fixed length, so that a list of names is in their order. `NAME` is 128 bits of an HMAC of the file's path or of the blob's CID. So a blob that two accounts have is there once.

**Each name ends with a tag**, `-` and 64 bits of an HMAC of the rest, with a key made of the backup's (`names::tagged`). It isn't shown above. Whoever may write there, but hasn't that key, can take objects away or spoil them, and can't add any that count: names say how far the log is, which piece has what others have too, and when things were, and all of that decides what a
cleaning removes and what a restore takes. A name without a right tag doesn't exist for any of our programs (`Hand::list`). It is counted as a stranger, and the operator hears of it. What somebody can do is to put an object back that was there earlier, under its own name: each place where that matters is below, in [When a server doesn't start](#when-a-server-doesnt-start).

**What a reader of the bucket learns.** No DID, no handle, no CID and no host. But the lives, how many files and blobs there are, about how many accounts, how long each blob is to the byte, when it came, and the positions of the log, which are the numbers of the public firehose. So size and time can tell which public post an object belongs to, and with it which account.

**An object** is `DBK1`, 32 random bytes, the text encrypted by ChaCha20-Poly1305 (RFC 8439), and its tag. The cipher's key is `HMAC(key, random bytes and the object's name)`, so no two objects have the same one, the nonce can be 0, and an object that somebody
has put under another name doesn't open. Whoever has the bucket can still take objects away, or show an old state of it. The first is noticed by a restore and by `check-backup`. The second can't be told from a server that died then, but by the time of the last sign of life.

**What isn't there**, and what an operator has to keep elsewhere: the backup's own key, the rotation key, the session secret and the administrator's password. The program says so at each start. The bucket has a MAC of each of the other three, so that `restore` can say whether those
that somebody kept are the right ones. The accounts' signing keys are in their rows, and so they are in the bucket, encrypted.

## How it gets there

**The log lane** is a thread that reads groups from the log's files behind the sync thread. It looks at each batch, as a start does, and sends the groups without the zeros behind them. A lone post takes 8 KB in the log and some 3 KB here. It sends what is durable at that moment and then rests until the next second. Without that a server on which somebody writes at every moment would send one small piece after the other as fast as the bucket takes them, and no checkpoint would ever have its turn. For whatever a batch names it sees to it that it is in the bucket:

- *An account's new files*: mostly they are there already, as the housekeeper gives them to the lanes when it has written them, and has the log name them only then. It waits for that at most a minute, and not at all if the bucket doesn't answer or the memory for the log is
  short: the server mustn't stand still for its backup. Then the piece waits instead, for two seconds. **After that the log goes on**, as one account may bring gigabytes, and nobody else's writes may stand behind them. Each piece says up to where all is there (`whole`), and `safeAt` goes by that. A restore to a point behind it has that one account without its file, so it is off.
  The store gives no two files one name (`Housekeeper::begin`). This crate doesn't count on that, since a file whose parts are from two would open, and be wrong, and nobody would hear of it before a restore. So whatever the housekeeper gives goes out whole, whatever is
  there, and after another one of its name. And what the log names is there only if this very process has sent it.
- *A blob*: it goes out at once, and the piece waits for it half a second at the most, since nobody's posts should wait for somebody's video. Each piece says up to where all blobs are there. One that was deleted before it was sent never comes, so `whole` stays in front of its piece until the log that says so is there too. A restore takes the newest point all the same, and names the blobs that it lacks, if there are any.

**Five threads send files and blobs**, each with a connection of its own. All take accounts' files first, since no piece goes out before those that it names. One takes nothing else, so that a few large videos can't hold up everybody's writes. Three take blobs before what a list has found to be missing, and one the other way round, so that the
first backup comes to its end also while much is uploaded.

**When a file of the log is full** (64 MB or 6 hours), its many small pieces are sent once more as a few large ones. Without that a restore would have to fetch 20,000 of them. The small ones stay for two days more, and until the large one has been opened (`cleaning::DOUBLE`): within a day the server notices a large one that was spoilt, and up to then they do its work. With a key that may not delete they stay for good, and there may be millions. So the list of pieces is read as it comes, and only those are kept in memory that no longer one has as well (`history::Last`). `tools/backup/many.py` tries it with two million.

**Once a day the server looks whether its log is there** as far as its own disk still has it (`standing::gap`). What is gone or damaged goes out once more. In a folder it reads the pieces for that. In a bucket it reads only those that are younger than their name says, as somebody has written over them: whoever keeps the bucket looks after the rest, and each byte that is read costs money. Until that is there again a restore ends in front of it, so what is called safe goes back to that moment.

**Whose it is.** Whatever is sent is counted by the account that it is of (`growth.rt`): files and blobs by their names, and batches of the log by the first account that they speak of. Once a day the log says how much that was and which accounts brought the most, as one account can bring far more than it may have on the disk. It is counted in memory, so a start begins with nothing.

**A list, once a day.** A thread goes through all accounts, and compares what they need with what the bucket has. What is missing goes out. So the first backup is a list like any other, and one that finds an empty bucket. What it found is written down as a list.
Then **old objects go**: what is only for points older than `BACKUP_KEEP` days. The oldest list that is still needed is the newest one from before that time. A checkpoint, or a piece of the log, that ends before what that point needs, goes. A thing goes if no list that is left has it, and if it came a day or more before the oldest of these was begun:
whatever is named after a list's start is either in it, or came later.
And **only a list that was made with every account read says that something isn't needed**. If the list that this would go by was made without some, the last one before it that had all takes its place, and that moment that of the time that somebody wants to go back to. So all that was needed then stays, and all that
came later, with every point since. That costs room for as long as nobody does anything about it, and the operator hears of it each day (below). It goes by the names alone, so it holds for `clean-backup` from another machine as well.
A list that is damaged is as if it weren't there, and then an earlier one counts. And before a small piece goes because a larger one has the same, or a checkpoint because a newer one is there, that other one is read, and has to open.
A clock that is wrong must not remove more than one that is right. So the present is the earlier one of our clock and the bucket's, a list counts as no older than those in front of it, and objects have the bucket's own times. If a list is two days or more later than the one before, the server was off, or its clock has just gone far ahead. Nobody
can tell, so nothing goes before the next one says the same.

**A thread of its own gives the signs of life and tells the operator** how it goes, as all others may wait for the bucket for hours, and that is just when somebody has to hear of it. The line that it is behind, and `GET /operator/backup`, say how old the newest safe moment is, whether the bucket answers or not.

**Something of ours may not be readable.** That must hold up nobody else, so it is tried four times in seven seconds, and then noted, and all else goes on. [What the server can't read](#what-the-server-cant-read) says what becomes of it.

**What was sent once may be gone**: somebody removes things, or a cleaning did, when nothing needed them. So a thing that is named again is looked up in the bucket's own list, and nothing but that says that a point is whole. This process's memory only says which of its objects are its own.

**A repository that comes as a whole** (`Store::load` in the store) is written straight into an account's two files, and the log only names them. They can have gigabytes. `load.rt` gives them to the lanes when the disk has them, the large one while the small one is still being written, and has the log name them
as soon as both are on the server's own disk. The piece that names them waits for two seconds like any other, and then goes out without them. What was read for an import that comes to nothing goes with the next list.

**After a start nothing goes out before the server knows where its log goes on there.** A busy one has a small piece there for each second of the last two days, and to list all of these takes 170 requests, one after the other. So it asks first only for those that begin in the last 48 MB of its log, as none is longer. Each group has 4 KB there at the least, so that are 13 lists at the most, and 17 more for the file of the log
that it goes on with. If the bucket has none of these, as after hours without it, it lists all from the oldest file of its log on. Whether anything in front of that is missing the daily look says.

**After a restart** nothing is kept that a crash could have spoilt: the names in the bucket say where the log goes on. A piece whose answer was lost is sent once more, and nothing else. Whether everything that the log named before that is there, this process can't know: the one before may not have been able to send something for a day, or somebody has removed it.
So the lister compares at each start what the state needs with the bucket's own list, and sends what is missing. That writes no new list. Until it is through, nothing is called safe, and `whole` stays where the last sign had it. For a million objects that is a thousand requests. And nothing is safe before there is something to begin a store with: a checkpoint, or the log from its very beginning. Before that it goes through the names of the log, as the process before may have ended while it mended a gap, and only the
end of the log is looked at to find out where it goes on.

**When the bucket is away**, everything waits and is tried again, after 0.2 s, then 0.4, and up to 30 s. A request on which nothing moves for 3 s is given up and sent again, on another connection. After a failure it gets 6 s, and then 12, and in front of that the time that its bytes take on a line of
100 KB/s, so that a slow line isn't taken for a dead one. To send an object twice does no harm, and with a bucket that lets one request in a hundred hang, the log would stand still for a minute at a time otherwise. The operator hears of a failure once it has lasted 10 s, and of a refusal at once. The log keeps what isn't out yet for the 25 hours for which it has events anyway. After that it goes, since a full disk is worse. Then the points before the gap stay good, and the next ones begin with a list and a checkpoint from behind it: one that was sent before has in its name that it needs what is gone (`Common::floor`), so the same one is sent
again as one that needs less, once the log is there up to the present. A process that begins finds out by the names whether it has to do that (`standing::cut_off`).

**What isn't an answer of the bucket.** Something in front of it may say 404 to everything while the bucket starts. So only one with the code `NoSuchKey` means that an object isn't there, and only to whoever asked for one object. With another code the list decides. Everything else is tried again, however long that takes.

**No thread ends without a word.** Each begins by `common::begin`. If one comes to its end before the server stops, and not because another server writes there, nobody does its work any more. Then the backup is `refused`, the log says so in capitals, and `why` names the thread. That would be a mistake of ours, and there was one: a thread took such a 404 for the end of its
work, and the state went on to say `well`.

**What is at risk, at worst.** If the disk is gone: what was written since the last piece, a second and a request. `alive` and the log say how much that is. If the bucket was away: since then. A loud line says so after 5 minutes, and then every hour.

**If somebody breaks into the server** they have its credentials for the bucket, and with those they could delete the backup too. So the server can do without the right to delete: with `BACKUP_DELETES=false` it never tries, and `diamondback clean-backup` removes what is no longer needed, from another machine and with another key. To overwrite is as bad as to delete, and S3 has no right to
write without that one, so this takes a bucket that keeps versions. A bucket's own rule that deletes what is old would be wrong here: a blob or a file is sent once, and is needed for as long as it is there. docs/BACKUPS.md has such a policy.

## What the server can't read

A disk gets bad spots, somebody takes a right away, a repair of the disk's own tables cuts a file off. A list without what this server can't read any more would be wrong in just the case in which somebody needs the backup. So there are two kinds of such things (`Common::lacks`, each with what the backup has of it, `Held`):

| | |
|---|---|
| **it isn't in the bucket** | the backup lacks it and goes on without: the piece goes out, the list is written, and the point counts as safe but for that |
| **it is there** | the only good one. The list has it, by the length that it has there |
| **the store has written the account without it** | it does that when it has waited for a day, as the log can't keep what a file should have forever (`Kind::AsIs` and `Kind::Holed` in the store). The newest state is less than an older one then. That one is the point in front of the piece of the log that names the new file, and the log's lane notes its time |

**Before anything is sent that the store hasn't just written, all of it is read and compared**: the sums of an account's file, a blob's digest, a checkpoint. What isn't as it was written isn't sent, so it never takes the place of a good one. A file has one name for good, and so has a blob, so whatever is there under that name as a whole is that.

**An account is broken** for a list if one of its files can't be read, or its rows, which say which blobs it has, or if the store has written it without something. Once a day the list also opens each blob's file that is there, without reading it, as nobody else would notice that a folder has gone. One that is as long as it was and has other bytes is seen only by `refetch`.

All of it is tried again each minute, a hundred things at a time, those first that have waited longest. `GET /operator/backup`, the log, `check-backup` and the sign of life say which things these are, and a new sign is given at once when that changes, as `restore` and `check-backup` go by it. The log says all of it once more each day, with the command that helps:

- `diamondback refetch FOLDER`, for a server that is stopped (`refetch.rt`): reads all accounts' files and blobs, and brings what isn't as it was. What comes is read as well before it gets its name. The log and the index stay as they are, so the same server goes on, in the same life.
- `diamondback restore --before` into another folder, once the store has written the account without something. That is another server for as long as it takes, and the account comes from there as from any other server (docs/BACKUPS.md, "An account that isn't whole").
- `BACKUP_LET_GO`: the operator says of an account, by its number, that it may stay as it is. Then no list counts it as broken, and old things go again.

## Lives

The numbers of the firehose must never be given out twice, and two servers must never write one copy. Both come down to one question: is this data folder the one that wrote last?

| At a start, or when the bucket can be reached | |
|---|---|
| nobody has written here | this is life 1 |
| the last piece in the bucket is in our log, byte for byte, or our log doesn't reach back to it, and our log goes on behind it | the same life goes on |
| **the bucket has more than our log, or something else** | this folder is an older copy, or the disk has lost something. **The server refuses to start**: to go on would give out numbers twice |
| our log jumps ahead where the bucket ends, or before | this folder was restored, and has been through its first start (below). It begins the next life, once the old server has given no new sign for 3 minutes |
| the bucket belongs to another server's data | the backup is refused, and the server serves |

A life begins with a claim, an object with a name of its own. Whoever has written one looks at all of them: if there is another for the same life, both take theirs back. A bucket may do what it was asked for long after we have stopped waiting for it, so there may be two for good. **The sign of life names the claim of whoever has gone on, and then only that one counts.** If there is no sign yet and nothing of the log, nobody has gone on, and each server that waits takes its own back. That needs only that a bucket's list has what was written before, which S3 and those that we tried promise. Where the bucket has conditional writes, claims and
pieces also use `If-None-Match`, which says so at once. A server that finds a later life than its own stops its backups for good, and says so again and again. It goes on serving, as nothing in a bucket should be able to end a server. If the bucket can't be reached at a start, the server starts, and looks later.

**Two logs may have the same positions.** An older copy that was served while its backup was away has gone on by itself, and so its log has something else than the old server's behind the place at which they parted. `renumber` can't know where that was. So before a new life goes on from an older one, the last piece in front of the jump is
compared with our own log, byte for byte and file for file (`standing::is_ours`). If it isn't the same, or nobody can tell, the new life goes on from none: all that our log has goes out, and all files of accounts, as both servers may have called one by the same position (`Lister::stands_alone_since`). For points of the old server from after they parted such an account
may then have what the other server wrote, and nothing says so. A program from before this went by the positions alone, and then a restore put the old server's log under the new life. The next start notices that as long as our log reaches back that far, which is a day, and begins another life. It looks at all the lives that this one goes on from, one from the other. After that the first checkpoint needs nothing from before the jump.

An older copy that has run by itself for longer than the log is kept, a day, can't be told from a server whose backup was away. Its backup goes on in the same life, with a gap and a checkpoint of its own, so what it has from then on is right. But the numbers of the firehose are given out twice, as without a backup.

### When a server doesn't start

**A start that is refused leaves the data as they were.** The store is open by then, but its housekeeper neither writes nor removes anything before it is known that these data may go on (`Gate::is_open`), or ten seconds have passed. Otherwise the log of an older copy would go on behind its end, where the old server's log has something else. Then `renumber` takes these numbers for
ones that both have, and whoever has an event from there doesn't hear that it is lost.

**Whoever may write to the bucket can keep the backup from going on, and never the server from starting.** The only starts that a backup refuses are those that would give out the firehose's numbers twice. For each of them there has to be something that only a server with these data can have made, and that says something new. An old sign that somebody has kept and puts there again says nothing new.

| It doesn't start | What it goes by | What somebody who may write there can make of it | How to go on all the same |
|---|---|---|---|
| **`THIS SERVER'S DATA ARE OLDER THAN ITS BACKUP`** | the name of a piece of this very life whose end our log hasn't reached, or the newest piece that opens, if our log has other bytes there | nothing: the name takes the key. They could only put back a piece that was there once, and then our log had come that far | `renumber`, or another `BACKUP_PREFIX` |
| **`this server's data were restored elsewhere`** | a claim of a later life, with the same store's mark | nothing, unless the same key is used at two places: then a claim from the other one could be put here. **Each server needs a key of its own** | another `BACKUP_PREFIX` |
| **`SOMEBODY HAS WRITTEN LIFE 3 OF THIS BACKUP`** | names of a later life whose claim is gone | they can remove that claim, but not make up the life | another `BACKUP_PREFIX` |
| A restored folder at its first start: **`AND THE BACKUP HAS MORE THAN THEY DO`** | names of pieces beyond what was there when the folder was made. That is written in the folder | nothing | restore again, or `renumber` |
| The same: **`the server that they are from is still running`** | two signs of life, one after the other, the later of which is newer than all that were there when the folder was made. Then the present time is written into the folder, so no sign from before counts at the next start | one start is refused if the old server has given signs since the restore and somebody has kept two of them. The next one isn't | start it once more |
| The same: the backup can't be reached | nothing that is there | whoever can take the bucket away can hold this up. It is the one start at which it matters | `renumber --without-looking` |

**In all other cases it starts, and at the most the backup waits or stops** (`GET /operator/backup`: `starting` with `why`, or `refused`):

- *A sign from another folder*, as after a server was moved, or a machine was started anew: whether another server gives them shows when the next one comes, in a minute. If none comes for three minutes there is none. If they go on, the backup waits until they end, and the log says that two servers have these data.
- *While it runs*, a sign of another server counts only if it is newer than this process, and comes twice. Then the backup stops, as somebody has started a copy.
- *The claim is gone*, or damaged: the server has it beside its store (`CLAIM-..`), and puts it back at a start and every five minutes.
- *The sign is damaged*: it is as if there were none, and the next one takes its place.
- *The backup is of another server's data*, or nothing there opens with this key: it is refused, or tried again and again, and the server serves.

## Clocks, and answers that nobody would give

**All waits go by a clock that nobody can set** (`Common::steady`): the next try, the next list, the signs, how long it has been behind. The other one is only for what is written into the bucket, and for people. Where the bucket has times of its own, those count: how old a sign is, whether an object is old enough to go, and what the old
server's clock says now, which is the time in its last sign and what the bucket's clock says has passed since then. `tools/backup/clocks.py` sets the clock of a server that runs, back and forth.

**Nothing in this crate may end the server**, and an index out of bounds or a sum that overflows would. What comes from the bucket is somebody else's until it opens: the names, the times, the lengths, the bodies. So no sum of those can overflow, no list of them takes all memory, and half a list isn't taken for a whole one.
`a_bucket_of_a_stranger` in `tools/rig/tests/tests/backup.rs` fills a folder with names and objects that nobody would write, and `tools/backup/stranger.py` runs the program on a bucket that answers like that.

## Restoring

1. From the names alone: the lives and how each goes on from the one before, the pieces, and the newest point, or the newest one before the time that was asked for (`History::last`). **The pieces may overlap.** A larger one ends where a group does, and that is often in the middle of a small one. If the next larger one isn't there, as the server ended before it was sent, the small one goes on
   from there. So the next piece is always the one that reaches furthest of all that begin at the end so far or in front of it. What two of them have both is the same, byte for byte. If one turns out to be damaged, all of this is done again as if it weren't there. `a_restore_goes_as_far_as_it_can` cuts thousands of logs at random and compares with another, slower way to reckon the same.
2. The checkpoint in front of it, and all pieces from the oldest position that it needs, into `log/`. The store opens them as after a crash. Then the index says which files each account has, and these say which blobs.
3. Files and blobs, 16 at a time. A blob has to have its CID. In each account's file every sum is checked.
4. **An account that isn't whole at this point comes back off**: a file of it isn't there, or the store has written it without something. All others are as they were at the point, as an older one would cost everybody what they have written since. `store/RESTORED` says which they are. The first start takes them down and deactivates them, with their newest rows as far as they can be read, and ends their
   sessions (`server::restored::mark`). Others hear nothing of them, neither then nor when the operator deletes what is left of one so that it can come again from an older moment: an AppView that hears of a deletion forgets the notifications too, and they don't come back with the records. The restore also says at which moment everybody was whole, how
   much later this one is, and the command for that: which of the two is right the operator has to say, and the newest one is what they get if they say nothing. The server's own rows (account 0) belong to all accounts, so if a file of those is missing the point is no good.
5. A file `store/RESTORED` says where all this is from, and the folder gets its name. Until then it is called `FOLDER.unfinished`, and a second try goes on with what is there, less what belongs to another point.

**What is wrong with the backup, and what isn't.** Each object that doesn't open counts as one that isn't there, and the operator hears its name.

| | |
|---|---|
| a blob is missing | it goes on without, names it, and ends with 4 |
| an account's file is missing | that account is off. The restore says at which moment it was whole |
| a larger piece of the log is damaged, and the small ones of which it was made are still there | they do it |
| a piece of the log, a checkpoint or a file of the server's own rows is missing | an older checkpoint does it for the same point, if there is one. Otherwise it says that this point can't be restored, and takes the newest one from before the log needed that object |
| **the bucket doesn't answer**, or this disk is full, or takes nothing | that says nothing about the point, so it ends after a minute and a half, and a second run goes on where it was. An older point would be wrong here: somebody could lose a day because of a line that was down for two minutes |

**What there should be and isn't.** The names, and the last sign of the server, say how far its log had come. If the point is in front of that, or a life is there without its claim and its sign, `restore` says so in its last line and ends with 4, `check-backup` ends with 1, and all sessions end, as with any older point.
So it is if the last life goes on from none before it and has nothing yet that can be restored: what comes back then is what another server had. If the last life has only begun, the newest state is the one that it went on from, and not what the server before wrote behind that (`History::kept`): somebody may have gone back on purpose.
A life without its claim and its sign is known by anything else that only it can have: a piece of the log, a checkpoint or a list, or a later claim that names it as the life that it goes on from. Our tag is in each of these names. And if a life has several claims, as after two servers began at once, its sign says which one is right. Without the sign it is the one from whose first
position the log goes on (`whose`). If that fits more than one or none, nobody knows which data that life went on from, so it counts as lost, unless nobody has written in it yet. One false alarm is left: a life in the middle whose claim and sign are gone counts as lost with `--before` also if nothing was written in it.

**Somebody asks for a moment, T.** Then what counts is whether anything from before T is gone, and that has no time any more. So `restore` goes by what is behind the point (`History::missing_behind`). If the piece right behind it is there, that has a later time, and so has all that follows. If it isn't, but another piece, the last sign or the claim of a life that goes on from there
says that the log went on, something from before T may be gone, and that counts as missing: the last line says so, with status 4. The same goes for a life that had begun by T and whose first piece is gone, or that goes on from none, and for a life without a claim, unless the one before it still wrote after T. A T behind everything that there ever was is no fault, and neither is a hole further on.

`tools/backup/rot.py` damages and removes one object after the other, and looks what comes back.

### The first start

A folder may be made today and started next week. It may even be from a trial, while the old server went on. So the first start of restored data does what no other does (`first.rt`), before the store is opened, and as long as `store/RESTORED` is there:

1. It reads the history again, of each backup that the settings name. **If one of them can't be reached, it doesn't start**: this is the one start at which that matters. Nor if none of them is the one that the data are from, or if there is none.
2. **If there is anything beyond what the bucket had when the folder was made, it doesn't start**, and says that the backup has to be restored again. Nobody has decided to go without that. This is about positions, so also a second server that was restored from it is seen.
3. If the old server has given a sign in the last 3 minutes it waits for the next one, for 3 minutes at the most. If one comes, it doesn't start.
4. **The jump**, see below, and rows in the store that say so. Then it looks a second time, as rows for a hundred thousand accounts take a while.
5. The file goes, and the server begins like any other. The claim of the next life comes right after that.

It may be cut off anywhere. Where the numbers go on is written into the file before anything of the jump is there, so the next start takes back half a jump (`store::jump::settle`), or finds a whole one.

`diamondback renumber FOLDER` does the same for whoever means these data, whatever the backup has: an older copy, or a folder from a trial. It waits for the old server's end as `restore` does, or takes somebody's word for that (`--old-has-ended`). `--without-looking` is for a backup that nobody can reach any more, and for a look at restored data without the backup's settings.

### Numbers, and what the network has seen

The old server may have given out more than the bucket has. A consumer that is ahead of us would be refused, or, once we passed its number, miss everything up to there without a word ([PUBLIC.md](../../docs/PUBLIC.md), section 5). So the log of a restored folder goes on at

    J = the largest of  first_position(now)  and  E + 2^40 + 32,768 for each millisecond since then

E is the largest position that anything in the bucket names, and it is from a time that we know: the last sign's. `now` is the first start and not the restore, by our clock or by the old server's, whichever is ahead, and the time since then is the longer one of what the bucket's clock and ours say, up to a petabyte's worth. A position is an offset in the log, so whatever the old server gave out later is E and the bytes that it has logged since. To come past J it would have had to write 1.1 TB more than 32 MB/s for the whole time, each group with a sync.
If the clock is behind by some hours, the 1.1 TB have room for that. Whoever knows a higher number, such as a relay's cursor, can give it. A jump uses up a 8,000th of the numbers that JavaScript reads well, and the restore refuses beyond the last.

The jump is made while nobody else has the folder: a new file of the log that begins at J, and then a checkpoint of the same state that says "from J on". No contract of the store had to change. The new start needs only what every start needs: a checkpoint, and the file that it names.

- **A consumer whose number is in between** has events that we don't have. It hears `#info OutdatedCursor`, and then gets all from J on. The row `s/j/` in the store has each such range, for good.
- **One whose number is from before L** misses nothing: what it never saw isn't ours any more either.
- **Accounts may have left.** One that moved away after L comes back as an active one. So the restored server first asks for the document of each account's DID, afresh. If that names another server, or the DID has ended, the account is deactivated here, and nothing is said about it. If the directory doesn't answer, or doesn't know the DID at all, the account waits: with the address of another directory in the settings no account would be left otherwise.
  One that was deleted here after L, and whose DID still names us, can't be told from any other. `GET /operator/backup` lists what was found, and the operator has to delete again whoever asked for it. A batch that deletes an account goes out at once and doesn't wait for the lane's second.
- **Repositories have gone back.** What was written after L is elsewhere and not here. So the restored server signs a new commit for each account with the same records, and sends `#account` and `#sync` for it. Whoever has other records for that account sees that the root is another one, and fetches it. Whoever has the same has nothing to do. `#identity` isn't sent, as
  no document has changed. The `rev` is later than any of the old server's, also if our clock is behind its: the row `s/j/` has the time by the clock that is ahead, and the clock for revs begins there at each start. If the old server was restored itself, and began its revs at such a time that is still to come, this one begins behind all that it can have given (`server::restored::begins_at`). The old clock is known by the last thing that came from it, as it may have been days ahead for a moment, long ago. If they are more than a day apart, one of them is wrong, and nobody takes a commit from tomorrow.
  So then the server doesn't start, and says both times.
- **Repositories in spaces** have gone back too, and they have revs of their own. Each gets a new one with the same records, and the space's host is told, as after a write. A syncer that knows something newer sees another hash, and fetches all of it (`crates/server/src/spaces/restored.rt`).
- **A relay takes only so many events** from a server that it doesn't know well ([PUBLIC.md](../../docs/PUBLIC.md)): 2,600 in an hour and 21,000 in a day. It reads no faster than that, so what people write now would wait behind all of these. So they are 15,000 a day at most (`BACKUP_ANNOUNCE`), a sixteenth of that at once, and some 1,500 in the first hour. Accounts that wrote last go first. An account that writes before its turn needs none: its commit doesn't fit on what others have, and they
  fetch the repository. What is still to do stands in rows of the store, so a restart goes on with it.
- **Sessions**: those from before L go on if L is the newest point and the session secret is the same. Whoever has refreshed after L signs in again. What was revoked after L is good again: an app password, a session, an old password. For the newest point that is a second of changes. For an older one it could be a password that was changed because somebody had stolen it,
  so there `restore` ends all sessions and app passwords, unless it is told `--keep-sessions`. `renumber` ends all sessions and leaves the app passwords. Whatever goes on, nothing that began after L counts, now or later (`crates/server/DESIGN.md`, "No epoch comes round again"). An old password itself can't be told from a new one, and the operator hears that.
- **Sign-ups that were under way.** The row `g/` of a DID says that it may be in the directory without an account. In a copy it can mean that the account was made right after L. `orphans.rt` doesn't end such a DID, since the row is another process's, and in a restored store the log says that such DIDs are to be left as they are.

## What the store gives

`crates/store/src/ship.rt` and `jump.rt`, both in the Rust dialect and without contracts: reading groups of the log, the names of an account's files, a hook in front of the batch that names new ones, and the jump. The hook is a call in `Housekeeper::name`, which has no contract. Nothing that is proved has changed, and nothing of it calls them.

## What is proved, and what isn't

**If `restore` ends with 0, nothing that the bucket still says speaks of more.** Whatever is gone or spoilt there: either what comes back is the newest state, or with `--before` the one of that time, its log is there without a hole from where the store needs it, each file and each blob that the state names has come, and none of the files was damaged when it was backed up. Or
the program doesn't say that nothing is missing. [Restoring.antt](specs/Restoring.antt) has that in full, at its end (`IsAll`), and is to be read. [Examples.antt](specs/Examples.antt) has small backups with each kind of loss, and four weaker readings that are proved wrong, the one that forgets the blobs among them. The status is 0 only if `is_all` in `src/plan.rt` is
true and no account is off, and `is_all` promises `IsAll`. All that decides is in that file, 24 functions, and `tools/rattle/prove.py backup --final` says:

    verdict: proved crate=backup functions=437 proved=24 by_trait=0 no_contract=413 refused=0 out_of_time=0 not_shown=0 derived=169 derived_open=0 other_errors=0

So 24 functions have a contract and do what it says. The other 413 have none, and in modules of the Rust dialect nothing rules out that one of them stops the program with a panic.

**What has to be taken for granted:**

- What the bucket lists is what is there, and an object that opens with our key is one that we have written, under the name that it has. A name with a right tag is one that we have given. That is HMAC's part, and that of `seal.rt` and `names.rt`. An object that doesn't open counts as not there, but its name counts, so that a spoilt piece is missed.
- The words that `history.rt` and `restore.rt` put into numbers for `plan.rt` are right: `History::known`, the last signs, the end of each name, which files and blobs came, and what the store found damaged in them. So is it that each piece which `is_all` hears of was opened, and has gone into the store's folder (`place`). These functions have no contracts. `fetch` says that a file came if all of its parts opened, and a blob only if its SHA-256 is its name's.
- What the names say is true. A server gives a piece the time of its last write, begins a life behind all positions of those before, and claims no life while the one before it still writes.
- The store makes of a checkpoint and a log what `Opens` says, and it looks itself whether it came to the point. It says which files the state names, too.

**What isn't said:**

- Whoever takes the end of a log away, and its names, and the last sign, and the claims, leaves nothing that speaks of it. Then nobody can tell, and the status is 0. The last sign is up to a minute old while the server runs, so of what came after it only the names speak.
- That the right names are written. `missing` promises that each blob which didn't come is among those that the program has to name, and `last_line` in `crates/diamondback/src/backups.rt` makes the last line of how many there are. Both are tested.
- That there is no false alarm is only tested: with 20,000 made-up histories, `tools/backup/rot.py` and `kills.py`. So is that the words name the right loss, and that the newest point is taken that can be made.
- `check-backup` asks `is_all` too, and ends with 0 only if that is true, but it goes by the names in the bucket and opens nothing without `--all`. What the server has named and not sent yet it leaves out, and says so in words of its own (`Checked::coming`). And it hears nothing of blobs that the server itself hasn't got: nothing in the bucket says that, only the server's log does.
- With two backups `is_all` goes by the names of the one that is restored. `Restored::compare` then looks whether the other one speaks of more, and takes the 0 back if so. That comes after the proof, and can only make a 4 of a 0. It is tested.

`tools/backup/planted.py` has 29 bugs in these functions, and a goal refuses each. Of six harmless changes five passed, and in the sixth only a name was gone.
