# The server

What a client can see is in docs/SURFACE.md. This is how it is made.

## A handler is a function

```rust
pub type Handler = fn(&mut Turn) -> Result<Done, Stop>;
```

A `Turn` has the request (credentials, checked parameters, checked body), a way to open Views, and the *facts* gathered so far. `Done` is an answer, and at most
one `Batch` to submit before it goes out. `Stop` is what `?` passes on:

- `Fault`: the answer is this error.
- `Cold`: something is only on disk, and this run may not wait.
- `Need(..)`: something slow has to be done first: a scrypt hash, a request to another server, or an upload written to its file.
- `Behind(..)`: it has to wait until others are done, such as the store with what it has to write. It runs again after this time, and at the end of the lane's queue.
- `Looked(..)`: an import has looked at so much of its file as may go at once. The next stride is paid for first, and comes when the others who wait for the lane had their turn. What it knows by then stays with the request, so that isn't done again.
- `Late(..)`: the answer is this error, but a tree was made before that was clear, so it costs the points that the write would have cost ("What an account writes", under "Blobs").

After `Cold`, `Need`, `Behind` and `Looked` the handler is **run again from the start**. So it is written straight down, as if everything were at hand, and has no callbacks. Most requests run
once: a warm createRecord or getRecord needs nothing. A test supplies the needs from a table and never opens a socket.

Rules that make this safe:

1. **No effects before the submit**, with two exceptions. A new account's genesis operation goes to the PLC directory first, since the account can't exist without its DID ("PLC operations" says how that is
   taken back). A mail goes out before its code is written, and once for each job: a code that nobody got is of no use, and a mail whose code isn't there asks for the next.
   A second one goes out only if the first one's code can't count any more: if it was used meanwhile, or if it was for a new password and somebody has set one ("Codes in mails").
2. **A fact is a value that was computed or fetched, never a decision.** It is found again by the whole question that it answers: a hash by password and salt, an
   answer from another server by method, URL and body. So it can't serve another question. Authorization, account status and whether a handle is free are worked out
   again in every run, from that run's View.
3. **Random values are facts too**, by name: a new account's keys, the salt, a session's ID. Otherwise a second run would build another operation than the one that was sent.
4. **Reruns are bounded.** At most 8 needs, 8 conflicts (40 on a lane's thread, but for imports, as several of those work for one account and only one of them can win at a time) and one cold rerun for each need. Over that the client gets 503 `NotEnoughResources` "Not Enough Resources". The log has a line for the needs, which would be our mistake, and the number of the conflicts, which clients can cause (refusals.rs).
   A job for which the store has no room yet runs again after a pause, for 5 s ("A write waits for the log's next file").
   Nothing that a client sends decides how many needs there are, and the most that any M1 handler has is 5 (createAccount).
5. **A request goes on if its client leaves.** The driver owns the run, not the connection, so a write that was submitted is finished and a hold is let go in every case.

### Writing one

```rust
/// com.atproto.sync.getLatestCommit
pub fn get_latest_commit(turn: &mut Turn) -> Result<Done, Stop> {
    let did = text_param(turn.params, "did").unwrap_or("");          // the lexicon said that it is there, and a DID
    let found = account::available(turn, did)?;                      // Cold, or the Fault that the reference gives
    let Some(head) = found.view.head() else {
        return Err(Fault::named("RepoNotFound", &format!("Could not find root for DID: {}", did)).into());
    };
    let answer = Obj::new().text("cid", &head.commit.to_text()).text("rev", head.rev.to_text().as_str());
    Ok(Done::read(answer.response()))
}
```

| For | Use |
|---|---|
| Parameters and body | `text_param`, `number_param`, `flag_param` on `turn.params`; `text_of`, `flag_of` on `turn.input`. Both passed `check_params` and `check_input`, so formats, limits and defaults are done. An uploaded body is `turn.bytes`, of the type `turn.mime` |
| Who asks | `turn.who`, checked by `route.auth` before the handler: `did()`, `owns(did)` |
| An account | `account::find` in any state; `find_active`; `usable(turn, name, is_active)` for the one that a write is for; `available` for repositories that anybody may read. `Found` has `number`, `did`, `account` (the `a/` row) and `view` |
| Rows, records, blocks | `found.view.meta(..)?`, `.scan_meta(..)?`, `.record(..)?`, `.list(..)?`, `.block(..)?`: `?` passes on Cold. `turn.root` is owner 0's View. All keys and values of rows are in rows.rt |
| Another View | Don't, unless it is another account's: everything from one `Found` is one state |
| Random values, and TIDs | `turn.draw(name, count)`, `turn.draw_tid(name)`, `turn.draw_tids(name, count)`: the same in every run. The next rev is `turn.server.next_rev(head.rev)?`, and needn't be |
| Time | `turn.now` in ms, `clock::iso`, `clock::datetime`. For what waits, counts or is remembered in memory `turn.steady` ("Which clock") |
| Slow things | `turn.hash`, `turn.check_password`, `turn.fetch(Question)?`, `turn.keep(..)`, `did::resolve`, `did::owner_of` |
| Opening a file | when `turn.reads` is `Cached`, `return Err(Stop::Cold)`: then it runs again on the disk lane |
| An error | `Fault::invalid(message)` (400 InvalidRequest), `Fault::named(name, message)` (400), `Fault::unauthorized`, `Fault::denied`, `Fault::internal(cause)`: the cause is logged, and the client gets a 500 that says nothing. `.into()` makes a `Stop` |
| An answer | `Obj::new().text(..).maybe(..).number(..).put(..).response()`, in the reference's order of members. `raw_response` for JSON that is made already. `Done::read(response)` |
| A write | `turn::batch()`, push into its fields, `Done::write(response, batch)`. Put every row that a decision rests on into `expect` with its View's `version()`; a commit's own `prev` guards the repository. A Conflict runs the handler again |
| A name that must be ours alone meanwhile | `turn.hold(rows::handle_key(..))`: `false` means that somebody else is at it |
| A blob whose `f/` row a batch removes, or leaves without a file for a takedown | `done.unneeded.push((account, cid))`: its file goes once the batch is durable |
| A batch that ends a password: the account's (`epoch`), an app password or a grant of an app | `done.ended = Some(account)`: once it is durable, what that one has uploaded goes if no record names it |

**The operator's own requests** are below `/operator/` (operator.rt), as no lexicon has them, in the table `OPERATOR` of route.rt with `Kind::Operator`. They run as any method does: admin's password, a body in JSON, XRPC's errors. No lexicon looks at what comes in, so each handler
begins with `operator::only`, which refuses what it doesn't know. A proxy in front closes the one path, and with it all that is added later.

Handlers don't look at `head` (but for proxy.rt, which passes it on), don't wait, don't start threads, and don't set headers that answer.rt sets (CORS, ETag, Vary, `Cache-Control: private`, rate limits). Nothing in one may panic on what a client sent: a panic ends
the process, since Rattle has no unwinding. So no `unwrap` on input, and no index or slice that input decides.

Others are asked last. A token, a handle or a DID in a request names the host that we would ask, and anybody can send one. So a handler first looks at all that it can see for itself, and asks only for a request that
could still succeed. createAccount gets `Who::Unproven` for that, whose `did()` is nobody, and calls `auth::prove` when the rest is right.

But for that rule the order of the checks is the reference's, since it decides which of several mistakes a client hears of, and so are the messages. docs/SURFACE.md has them with their places; where it disagrees with the reference's code, the code is
right and SURFACE.md has to be corrected.

Tests are in tools/surface/tests, which drives jobs without sockets: `World::new()`, `world.ask(&Ask::post(nsid, body).bearer(token))`, and what other servers say in `world.net`. `tools/surface/check.sh` runs them.

### The driver (drive.rt)

```
event loop:  head -> admit: route, method, size of the body, and an app's proof if its body is still to come (OAUTH.md, "Before the body")
             body -> run with Reads::Cached
                       Done, no batch   -> answer; to a POST and under com.atproto.sync once all that it can have seen is durable
                       Done, batch      -> its points (pay.rs) -> submit -> (sync thread) durable -> answer
                       Conflict         -> run again; the View is new
                       Fault            -> as Done without a batch
                       Cold             -> disk lane: run with Reads::Wait. A body that is packed or over 16 KB always comes here
                       Need a hash      -> scrypt lane: compute, run with Reads::Wait
                       Need a request   -> http::Client; its callback on the loop runs again with Reads::Cached
                       Need what somebody else is finding out -> wait; once that one has it, disk lane: run again with Reads::Wait (crowds.rt)
                       Need a file      -> disk lane: write and sync the upload, run again
                       Part             -> submit -> run again, when its turn comes. The answer waits for the last batch
                       Pass             -> http::Client, with the body as it comes; its callback on the loop answers, with that body as it comes,
                                           or reads it and runs again, if the account has written what isn't in it
```

**A body that nobody wants** is refused as soon as its head is here, and http reads what still comes of it and throws it away, as many clients look for the answer only when they have sent all. If its head says that it has no more than 256 KiB, and
the client didn't ask with `Expect` whether to send it, the connection goes on after that. For all others it ends: once 5 s pass without a byte, and 30 s after the answer at the latest, or later if an app was refused that announced no more than we would have taken (`Admit::Refuse`; OAUTH.md says how long).

A conflict means that somebody else's batch came in between, and that one was in memory a moment ago, so the next run on the loop almost always wins. createSession has a floor of 350 ms: the driver
holds back the answer of a method with a floor, on a timer thread, without holding any other.

A read sees a batch from `submit` on, before it is on disk, so a handler that writes nothing can rest on one that a crash takes back: a deleteRecord that finds the record gone, a putRecord that finds
it there already, an error that says that a name is taken. So the driver, and not the handler, holds every answer to a POST until all that was submitted before the job's last look is durable
(`Store::now`), and every answer under com.atproto.sync.*, as a relay must not see a signed commit that then never was. If nothing is under way they go out at once. **The other GETs don't wait: getRecord, listRecords, describeRepo, getSession and
so on can show a write that isn't durable yet, and that is gone after a crash.** Its writer hasn't been told then that it happened.

**A request that waits has its text, and nothing parsed.** A thousand may wait for the disk, and http counts what came over the network, until the answer is out. A parsed body can take a hundred times that: 48 MB for a createRecord of 1
MB with 262,144 numbers. So `Job::run` lets go of it at the end of each run, whatever comes next, and the next run parses the text again. For the few methods that write a record or preferences that's up to 262,144 values, and 4,096 or
16,384 for all others (`Body` in route.rs). Only what a thread works on now is parsed, on 8 disk threads and the event loops. An import of several runs keeps more than its file: where each block is in it, and what its new files are at. Both have bounds of their own ("An account that moves here"), and none of it is what `Job::input` had. JSON that came packed or is long needs the disk's lane in each run, also after another server's answer. If
that is full by then the request ends as it would with any cold read there. No client that we know packs JSON. A body that came packed and isn't JSON stays unpacked, and http knows only its packed size. The disk's thread that unpacks an
upload also writes its file, so that is 8 at a time, and in the lane `import` it is 256 MiB together. If files have to go after the answer, the job lets go of the text too (`Job::let_go`), as http has stopped counting it by then.

**An event loop parses 16 KB at a time at the most** (`MOST_ON_LOOP`, input.rs). What a body costs goes by what is in it, and 1 MB can be 100 ms. With 27 of those a second, from one account at three addresses, one in twenty of others' reads took over 200 ms, and 7 now. The disk's thread that parses a longer one looks
with `Reads::Wait` and commits in the same run, so it is parsed once, also if something is cold. A shorter one is parsed twice then. A post is about 1 KB. The row of an account's preferences, which can have 299 KB, counts like a body (prefs.rs). This is the processor time of a whole createRecord, from its first byte to the durable commit, with the dearest contents of 13 kinds:

| | rustc's program | Rattle's, with checks |
|---|---|---|
| 16 KB | 1.0 ms | 0.8 ms |
| 32 KB | 2.5 ms (arrays in one another) | 1.9 ms |
| 64 KB | 4.0 ms (the same) | 3.5 ms |

If `when_durable` reports a failure the process exits at once and answers nobody: memory is then ahead of the disk. So it does on `Closed`.

**A write waits for the log's next file.** For a fraction of a second after a start, and now and then under heavy imports, the log's last file is full and the next one isn't there yet (`SubmitError::NotYet`). Whatever the job wanted to write, it runs again after 25 ms, and then after as long
again as it has waited, up to half a second at a time (`Step::Later`). In between it is with the timer's thread, and takes none of an event loop or of a lane: there can be hundreds of them, and the imports have a single thread. Then it goes to the end of the lane `disk`, or `import`, whose places it doesn't need, as it has begun.
Each time the handler runs from its start, so it sees what others have written meanwhile, and a token that has ended meanwhile is refused. After 5 s it is a 503, as it is at once if the disk doesn't take the file (`Full`). A large import whose files are written waits for up to 30 s with their batch, for either of them. Only the time in a row counts: as soon as a run ends in anything else, such as a wait for others, the next wait has all of its own. What nobody asked for
(the sweeps) doesn't wait, and tries again the next time.
Before this a createRecord got that 503 in 40 of 40 starts after a kill with a file that was almost full, until 0.33 s after the server took requests at the latest, and so did 4 of 148 imports while four accounts sent 25 MB each all the time.

### The lanes (lanes.rt)

Work that would keep an event loop from its other clients goes to threads. Six lanes, so that a flood of sign-ins can't stop cold reads, nor the other way round, and imports and those who count what they have neither:

| Lane | What | Threads | For one of them | Queue | From one client, and of one account |
|---|---|---|---|---|---|
| scrypt | hashing a password: about 50 ms of CPU and 16 MB each | half the cores, 1 to 4 | all | 64 | 4 |
| disk | cold runs, bodies that are long or packed, pieces of cold exports and old events, blob files | 8: they mostly wait | 6 | 1,024 | 32 |
| import | importRepo, all of it but a look at the file's head | 1 | 1 | 8 | 2 |
| arrival | an importRepo's body that comes slowly or is long, into its file. A thread waits for its sender | 8 | all | none: whoever comes when all are busy gets a 503, or the place of one that is too slow ("A repository that no batch has room for") | 2, and one of an account |
| upload | a blob of more than 8 MiB, into its file ("A blob that is too long for memory") | 10: 8 for uploads and 2 for blobs that this server fetches | all | none for its threads: whoever finds no place waits without one ("Who waits for a place"). One that this server fetches waits before it asks for it | 4, and two of an account. Of those that are fetched one |
| count | checkAccountStatus and listMissingBlobs, once they have taken 2,000 steps or something is cold | 2 | 1 | 64 | 4 |

**A lane has as few threads as its work needs**, up to the number above: whichever thread rested last gets the next piece, another one comes only if none rests, and one that nobody has called for 10 s ends, but for the last. Work never waits while a thread rests or one more may be had. A thread
keeps memory of its own, as Rattle's allocator has a heap for each: a page of 512 KB or 2 MB for nearly every size above 8 KB that it ever asked for, and only the thread itself, or its end, gives those back. With eight threads that took turns each of them came to have all
of these. For the same reason a thread calls `std::alloc::release_kept` after every 1,000 pieces, and the last one also when it has rested for 10 s. Under rustc that does nothing (tools/strip.py).

**In each lane those who have work take turns.** An account is one of them, whatever its sessions and their addresses are, and so is an address where nobody is signed in. So whoever has much there waits for themselves, and somebody with one piece waits for one of each of the others at the most, and hardly at all
while a thread is left that the busiest can't have. With one queue for all, one account that sent 45 packed writes of 1 MB a second from five addresses kept others' small packed writes waiting for 1.4 s in the median. Now that's 8 ms, 41 for one in twenty, and the 503s are all the sender's own.

**If there is no room left, whoever has most makes some.** A newcomer gets the place of the newest work that waits of whoever has the most, if those then still have as many places as the newcomer. That work ends with the 503 that the newcomer would have had. So nobody gets more by asking more often, and what a thread is at is never taken away.
This holds for each of the three bounds: that for everybody, that of an address (between those who are signed in there), and that of an account (between the addresses that its sessions have, so a stolen session at another address can't have all of its 32 places at the disk).

**Among those who want a password hashed there are three ranks** (`Rank`), as there can always be more strangers than places. Whoever sends passwords from more addresses than there are places would otherwise keep everybody out:

| | Who | Places that nobody else gets | Of eight turns, if all three wait |
|---|---|---|---|
| known | Whoever is in all likelihood no stranger (below). All with the same name share: an account, or an invite code | 24 of the 64 | 4 |
| usual | everybody else, by address | 24 | 3 |
| last | an address that sent five wrong passwords within an hour, whosever they were meant to be | none | 1 |

If there is no room, a higher rank takes a place of a lower one that has more than is kept for it. A lower rank gets back what is kept for it in the same way, before anybody of its own has to go. Then whoever has most in the same rank makes room, as above. A known one who finds no room there still gets what a stranger would. So whoever has an account isn't kept out by strangers, however many addresses they have, and a newcomer isn't
as long as the strangers' addresses have been there before. Of the honest sign-ins beside strangers who send the next one as soon as the last is refused, so many went through (`tools/surface/signs.py`, 4 threads, each address with 4 or 8 at a time, 20 s, rustc's program):

| Strangers | one queue | by address | with ranks: from a new network | with ranks: from one where they have been | how long, with ranks |
|---|---|---|---|---|---|
| 24 addresses with 4 | 7 of 27 | 27 of 27 | 28 of 28 | 28 of 28 | 0.4 s in the median, 0.4 at the most |
| 60 with 8 | 2 of 28 | 21 of 21 | 24 of 24 | 24 of 24 | 0.4 s and 1.1 |
| 100 with 4 | 6 of 26 | 3 of 26 | 24 of 24 | 24 of 24 | 0.5 s and 0.8 |
| 200 with 4 | | | 23 of 24 | 25 of 25 | 0.5 s and 1.1 |
| 480 at a time, each from an address of its own | | 1 of 27 | 8 of 24 | 24 of 24 | 0.5 s and 0.9 |

With Rattle's program all known ones came through too, 179 of 179, and of the new ones 16 of 22 beside 200 addresses and 2 of 28 beside those that never come back. For such a flood there is nothing that tells a newcomer from it.

**Whom we know** (`Turn::trusted`) has to be clear before anything is hashed:

- **Whoever signs in from a network where this account's password was right before**, within 30 days (networks.rt). A network is 256 addresses of IPv4, as many people's addresses change, or 64 bits of IPv6. Each account has eight at the most, in the row `j/`, and the one that was used longest ago makes room. The row has a MAC of the network and the DID, so whoever has the
  data can't read from it where somebody lives. It's written with the first sign-in of a day from there. A session that is refreshed there renews it. It brings in no other network, as it may be stolen. An app password brings in none and renews none, neither when somebody signs in with it nor with its sessions, as programs run anywhere, and it needs no place in this lane.
- **Whoever chooses a new password with a right code from a mail**, and then whoever signs in from there: the new password's row `j/` begins with that network. All that there were before count no more, and nor do they after any other change of the password, since the row names the password that it is for. So the way back into an account needs no luck, from the
  mail (which has places of its own among the requests to other servers) to the first session.
- **Whoever signs up with an invite code that is still good.** All who have the same code share. Without one a sign-up is a stranger's.
- Whoever deletes an account, from such a network. And whoever has a session, or the operator's password: what they do is hashed as theirs.

Making an app password and signing in with one takes no hash and no place here at all ("App passwords").

**Who learns what from it.** The answers are the same, and so is the time that they take, as the rank only counts when others wait. While there is a flood, a stranger in the same 256 addresses as the owner could learn that somebody has signed in to this account from there within 30 days, as they get a place that others don't. From anywhere else each name is like
one that nobody has. Whoever has the right password hears that anyway.

**Five wrong ones and then last** hurts nobody who is alone: many people can share an address, so nobody is refused for what others send from there, and whom we know stays so. It counts all names together, which the limits of createSession don't (30 in 5 minutes and 300 a day for each name and address, as in the reference). A right password takes nothing back, or whoever has an account could begin anew each time. App passwords don't count, and nor does what was refused without a look. It holds without rate limits too (`DIAMONDBACK_RATE_LIMITS`), as it only says who goes first.

Somebody can do this to an address on purpose, one that a school or a phone company's customers share (exactly that one with IPv4, and 48 bits of IPv6, which can be 65,536 phones). For an hour after that, and only while the lane is full, somebody new at that address finds no place. Whoever has signed in from there before does, and so does whoever
signs up with an invite code, resets a password by mail, or signs in with an app password. Without this rank it would take more, and still work: an address has four places in all, so whoever holds these there keeps out a new person at the same address, also without a flood. Then the right answer is the mail for a new password: its code makes that
network a known one.

**Whoever has waited for 10 s has given up**, so that hash isn't made and the answer is a 503. With four threads nobody waits so long: 64 hashes are 0.8 s. With one thread that has only half a core they are some 6 s. Whether a client is still there can't be told: http sees no difference between one that is gone and one that only has nothing more to send.

**What there is no answer to: somebody with many accounts here** has as many shares among the known ones. Beside 540 strangers, honest sign-ins from their known network came through 18 times of 24 when the same people had 40 accounts and kept one sign-in going for each, and 2 times of 24 with 60 accounts. A new password by mail
has no better place then. Sessions that there are go on, and so do app passwords. Where codes are required this takes as many codes. **On an open server it takes 60 sign-ups, so whoever runs one can:**

- require codes (`DIAMONDBACK_INVITE_REQUIRED=true`), which stops more of them, but not those that are there;
- take such accounts down (com.atproto.admin.updateSubjectStatus). From then on they are strangers here, and count by address (`networks::is_known`). The log says that there was no place for so many passwords, but not for whose;
- have the proxy in front limit createSession for each address, or stop who sends it from very many.

An IPv6 address counts by its first 48 bits here, as whoever has a network has all of its 65,536 parts of 64 bits. The places that one client may have go by 64 bits, as everywhere.

"One client" is an IPv4 address, or the first 64 bits of an IPv6 address, as whoever has one has all of those, so one of them can't fill a lane. Who it is, http says and nobody else (`Head::client`, and from there `Turn::client`): the peer, or whom the header names that
`DIAMONDBACK_CLIENT_HEADER` is set to. If the proxy names nobody the answer is a 400 before anything else is looked at (`Pds::client_of`), as all visitors would share the proxy's own limits. Only `/xrpc/_health` is answered then too, since who asks
that on this machine goes past the proxy. Nothing in this crate reads such a header, or the peer's address. Full, for all or for this client: 503
`NotEnoughResources` "Not Enough Resources" with `Retry-After: 1`. So 64 hashes take 64 x 50 ms / threads, and on one core that is 3 s. That's the longest wait of whoever is as likely to get a turn as others. Rate limits are counted before a request may queue.

**Requests to other servers** take no thread, but they have places too, of four kinds. For all of them it is the driver and shares.rt that say whose a place is, and no method, so none can forget it:

| | In all | From one address | Of one account |
|---|---|---|---|
| what we ask because of a request with a session, or with the operator's password | 192 | 16 | 8, whatever its sessions and their addresses are. The operator is one more account |
| the same without a session, such as at a sign-up | 160 | 16 | |
| mails | 64 | 8 | each purpose has a hold and a pause (mail.rt), so there are a few at once at the most |
| what is passed on ("The way through to other servers") | 512, and 128 for strangers | 64, and 16 for a stranger's | 32 |

- Whoever has a session can turn the account on again and again, from any number of addresses, and each time we ask the PLC directory. When there were 256 places for everybody, and only the address counted, one account could take them all: 900 connections that turned one on and
  off had 41 of 132 sign-ups and new handles of others refused. With these places none of 258 was. The ninth is a 503 now, and that is all that the others notice of it. The account's owner may get that too, until a new password ends the session: that takes a mail and no other place.
- Strangers can make us ask servers of theirs, which take three seconds each time. So they have places of their own, and take none from those who have an account.
- But for mails nobody gets more than an eighth of what is free. So the last few go to whoever has none yet.
- When mails had the same places as all others, 900 connections that turned one account on and off kept its owner from a mail for a new password in 3 tries of 6, with a 503.

An export or a firehose replay has at most one piece queued at a time, which counts as its address's, and waits for its turn again for the next, so many long streams share the lane evenly. A stream that has started is never refused;
at most 256 may be open, and 16 for one client, and the next getRepo gets the 503. The firehose's consumers have slots of their own, 1,024 and 16 (hose.rt).

With one core the hashes also compete with the loop for CPU time. The kernel shares it fairly between threads, so the loop keeps at least 1 / (1 + scrypt threads) of the core; there is one scrypt thread then.

Whatever answers 503 since there wasn't enough of something counts that in `Refusals` with its reason, a full store too, and so does the 400 for a client without a name. The log gets the first at once, and then at most a line a minute with how many there were
since the last one, by reason. The thread of the sweeper logs what is left if nobody comes after them, and `Pds::close` the last.

**Who has something to do only now and then sleeps until then** (bell.rt): the threads for rounds, for warnings and what is told again, and the courier. The store calls them when a batch writes a row that they care for (`Store::on_rows`), and the first refusal that isn't logged at once rings too. Each looks at its rows
before it sleeps, so what a server left behind is found at the next start, and at the most an hour later whatever happens. While there are rows that are due later, the courier sleeps until the first of them, and the others look every few seconds. Before, all of them always did, and that was most of what an idle server did (docs/PERFORMANCE.md, "A small server at rest"). Only the sweep of every five minutes goes by the clock.

## Rows

What isn't a record is a meta row: an owner, a key and a value. A key starts with one letter and `/`; parts are divided by a zero byte where they can hold a `/`. Values are canonical DAG-CBOR
maps, unless said otherwise, so a field can be added later and a row can be read by hand. Everything of one account is under that account and goes with it. Each kind has a letter of its own, or a second one, and none begins with another's (`no_row_has_the_key_of_another`, rows.rt, has all of them in two lists, and
fails if somebody adds one without a word there). Two changes that each take the same key for a row of their own merge without a conflict, and what follows is bad: a sign-in could end the row of an import that way, and half of a repository would be activated.

**Owner 0, the server**

| Key | Value | |
|---|---|---|
| `h/<handle>` | account number (4 bytes, big-endian), then the DID | lower case. Also of accounts that are taken down or deactivated |
| `e/<email>` | the same | lower case. Also the address that an account had before, while it is held. After that the row counts for nothing (`account::is_free`) |
| `i/<code>` | uses, disabled, for, by, at | an invite code: how many uses are left |
| `u/<code>\0<did>` | at | who used it. It stays when that account is deleted |
| `v/<account>/<created>/<code>` | empty | this code is that account's to give to others. The operator writes any text there, so `account` is its SHA-256 in hex. `created` has 16 hex digits, so the oldest comes first. Codes that are nobody's (`admin`) have none, and neither has a code from an older program. So getAccountInviteCodes and what getAccountInfo says of `invites` leave those out. disableInviteCodes doesn't go by these rows, but looks at every `i/` |
| `g/<did>` | operation, sent, claimed, tries, next, said | a DID that we made, which the PLC directory may have and no account has yet, or ever will. See "PLC operations" |
| `w/<account>` | when, did | the account has just become active, and others hear so once more at that time (again.rt). See "Who leaves goes without a word" |
| `y/<account>` | did, handle, tries, next, refused, waited, said | a warning that is due: the account has another address without a code from the one before, which has to hear of it. See "An address that changes without a code". `account` has 8 hex digits |
| `s/j/<to>` | life, from, to, of, at, accounts, raises | these data were restored from a backup, and the log goes on at `to`. `raises`: the program that did it raises epochs far enough, or has ended all sessions. "After a restore" has the rest |
| `s/a/<order>/<account>` | when its document was looked at, or empty | an account that others are to hear of after a restore. `order` puts those first that wrote last, and `account` has 8 hex digits |
| `s/f/<account>` | did, what, at | what was found out about it then, for the operator |
| `s/u/<account>` | did, what, at | a restore has brought it back without something that it had, so it is off. `at` says when the backup last had all of it, or 0, and `what` is empty. The row goes when the account is deleted or active again |
| `r/<name>` | as `h/` | which account a code for a new password is for. "Codes in mails" says what `name` is |
| `b/<created>/<account>/<cid>` | empty | a note to look at this upload 6 hours after it came. `created` has 16 hex digits, so they are in that order |
| `d/s/<sha256>`, `d/k/<sha256>` | curve (1 byte), secret (32 bytes) | a signing key and a KEM key that were reserved before there is an account. The hash is of the DID that it is for, or else of the key itself |
| `k/a` | task, sends, pause, began, ended, stands, last, seen, right, others, by, url, away, next, tries | the operator's round through the DIDs of all accounts, the last one or the one under way: what it does, and how far it is ("Another address, and other keys") |
| `k/r/<account>` | did, is, answer, round, next, tries | what that round has found at an account that isn't as it should be, or has changed. `account` has 8 hex digits, here and in the next |
| `k/i/<account>` | did, at, operation, handle, epoch, moves | an operation for this account's DID went out, or was about to, and its own rows don't say so yet. `operation` is its CID |
| `k/h` | names | the names under which this server has run with these data, the present one last |
| `l/` | relays, each with relay and asked | when each relay was asked to read our firehose, the last 8 times ("Asking relays to come") |
| `c/u/<ends>/<account>` | empty | a note to look whether this account's upload is over by then ("A file that comes in pieces"). `ends` has 16 hex digits and `account` 8 |
| `c/p/<account>` | empty | this account's data are being fetched ("An account that is fetched"). `account` has 8 hex digits |
| `f/<account>` | `looked` and the account's epoch, or empty | this account has YubiKeys: for the operator's list, for the word at the start if the settings are gone, and for `yubikeys::mend`. It is empty if the program that wrote it doesn't know the `looked` of `a/`. Another epoch than the account's is no fault: a takedown and a new password don't write it here, and the next start does. `account` has 8 hex digits |
| `d/` | count | how many notes there are. Whoever adds one expects this row to be as they read it |
| `d/t/<created>/<s or k>/<sha256>` | empty | a note for each, in the order in which they came. The oldest goes when there are 10,000. A key that was used leaves its note until then |

**Owner = an account**

| Key | Value | |
|---|---|---|
| `a/` | handle, email, created, confirmed, deactivated, deleteAfter, takedown, noInvites, invite, epoch, factor, looked, readdressed, before, undo, and one of due, runs, stands | the account. Times are milliseconds since 1970. `invite` is the code that it came with. It is missing if an older program has made the account, or has written the row since: then getAccountInfo has no `invitedBy`, but `uses` in getInviteCodes still has it. A takedown, its end, a new password and a YubiKey that goes give the account another `epoch`, which ends all sessions (`rows::next_epoch`). `factor`: signing in with the password takes a code from a mail too. `looked` is there if the account has YubiKeys: up to which `s/j/` a program that knows of it has looked at it ("After an older program"). The rest is there if the address changed without a code: when, the one from before, what its code is made from, and how far the 72 hours are |
| `p/` | `salthex:hashhex` as text, with `yubikey:` in front if the account has YubiKeys | the password |
| `g/of` | did | whose agent the account is ("Agent accounts"). Only the batch that makes the account writes it. No row: nobody's |
| `y/` | keys, each with id, name, added, last | the YubiKeys, 5 at most. `id` is what all codes of the key begin with. `last` is the count in the last code that was used here, and the next one has to have more ("YubiKeys"). No row: none |
| `k/sign`, `k/kem` | curve (1 byte), secret (32 bytes) | the KEM key is only there because the genesis operation names it |
| `k/next` | sign, kem, at | keys that take the place of those two once the DID's document has them |
| `s/<jti>` | expires, app, mark, next, epoch, first | a refresh token. `app` is the name of the app password that the session began with, and `mark` tells that from a later one with the same name. `next` is set when it has been used. It counts only while the account has the same `epoch`. `first` is the name of the first token of this session, for what it has asked for ("What an account writes") |
| `m/<purpose>` | digest, created, seed, first | a code that was mailed, such as the one for `delete`: when the last mail with it went out, what it is made from, with a secret that isn't here, and when the first went out. One for each purpose |
| `m/reset/<name>` | digest, created | a code for a new password. An account may have several |
| `w/<name>` | hash, privileged, created | an app password. `hash` is `hmac-sha256:hex`, or in a row that an older program has made a slow hash as in `p/`, with which nobody can sign in. There are 100 at most, and sign-in reads them all |
| `q/<mark>` | empty | a session here began with the app password that has this `mark`, and nobody has revoked it. Its access tokens say the mark, and count only while this row is there |
| `n/` | a JSON array | what it has set for app.bsky, in that order (prefs.rt). It is JSON as clients sent it, since a number in it may be one that CBOR of ours can't have. No row: nothing |
| `f/<cid>` | mime, size, temporary, by, created, takedown, gone | a blob. The bytes are in the file `blobs/<account>/<cid>`, unless the row says `gone`: then there is only its takedown. `by`: which password it came with, as long as no record names it. It is the account's `epoch`, and for a program also the key of its row `q/<mark>` or `o/g/<id>` (`staged::password`). `created` is 0 if it was taken down without a file |
| `c/` | commit, began, epoch, at | **nobody writes this one any more.** An older program brought large repositories in parts, and this one says that such an import isn't at its end: the CID of the commit in its file, when, the account's `epoch` then, and the commit that its last part made. As long as this is there nobody can activate the account, unless its password has changed since, or its repository's commit is another one |
| `j/` | password, seen | from where somebody has signed in with the password, so that they go before strangers ("The lanes"). `seen` has for each network 64 bits of a MAC of it and the day, counted from 1970, the last one last. `password` is 64 bits of the SHA-256 of the row `p/`: with another one all of this counts for nothing. |
| `i/u` | id, epoch, began, length, ends, status, answer | the repository that comes in pieces, or what its import has said: `status`, and `answer` if that is an error. How much of it is here says its file, `blobs/<account>/upload-<id>` |
| `i/p` | began, epoch, source, step, end, ended, problem, next, tries, from, fetched, bytes, missing, inARow, day, asked, dayBytes | how far this account's last pull is, or how it ended. `from` is the first blob that isn't known to be here or not to be had; the numbers after that are for all that comes before it, and `day`, `asked` and `dayBytes` for one day |
| `i/g/<began>` | empty | that pull goes on. `began` has 16 hex digits |
| `b/` | by, count, bytes, all | `by`: for each password how many of its uploads no record names yet, and what they take. Those that count for none are at an empty name. `all` is what all blobs of the account take. `count` and `bytes` are the sums of `by`, which only older programs read. Whoever changes one of these expects this row to be as they read it |
| `x/<cid>\0<collection>/<rkey>` | the commit's rev (13 bytes) | this record refers to this blob. listBlobs reads these in order; `since` compares the rev |
| `l/<collection>\0<subject>\0<rkey>` | empty | what a like, repost, follow or block points at. A subject over 128 bytes stands there as `#` and its SHA-256 in hex, since a key may have 1,024 bytes |
| `t/<collection>/<rkey>` | the moderator's reference, as text | a record that is taken down. A commit that deletes a record always writes that there is none, so a takedown at the same time gets a Conflict |

`f/`, `x/` and `l/` change in the batch of the commit that changes the record, so they can't disagree with it.

**An older program.** An operator can go back to the program from before an update, with the data written since (docs/PUBLIC.md). So what an older one asks for in a row is always written, and what a newer one has added there may do no harm where nobody looks at it. The
tests in rows.rs have the older readers and writers, word for word. This is all that has changed since the older program that they stand for:

| Row | New | What that one does with it, and what this one finds afterwards |
|---|---|---|
| `b/` | `by` | It takes `count` and `bytes` for the account's, which they are. Its limit is 1,000 for all together, so with more than that it refuses uploads, for 6 hours at most. It leaves `by` out when it writes the row. So a row without it is another program's, and this one counts anew by the rows of all the account's blobs (`staged::count_anew`), until a batch of the account writes the row. The sweeper only looks and writes none, so it counts such an account anew every 5 minutes, for the 6 hours that uploads can wait: 0.8 to 1.4 s of its own thread for a million blobs in 5,000 accounts |
| `f/` | `by` | It ends no uploads with their password, but only after 6 hours. A row that it writes has no `by`, so that upload counts for no password here, and stays for its 6 hours. It leaves `b/` as it is if an upload comes that waits already. Then more count for a password here than its rows say, until one of those goes: this one doesn't find it in `b/`, and counts anew |
| `f/` | `gone` | It says that the blob is taken down, and refuses an upload of it. **If it ends the takedown, a row stays that says that the blob is here, without its file.** But `created` is still 0 there, so the next upload here takes it for a new one, and until then it counts for nothing (`Blob::is_counted`). An upload there brings the file and leaves the row as it is. If that is never named, and never uploaded here, the file stays. If the takedown came before the blob, its size there stays 0, and getBlob is a 500 until it is uploaded once more here. Somebody who names the blob without an upload has a record with a picture that nobody gets, until they upload it. It counts these rows in checkAccountStatus, and in `all` if it has to add that up |
| `q/<mark>` | the row | It doesn't look at the mark in an access token, and leaves the row when somebody revokes an app password. So a token that this program had made before still works there for the rest of its two hours, and here too if the operator comes back within them. It can't be refreshed, and a new password ends it |
| `c/u/`, `i/u` | the rows | It doesn't look at them. Its start removes the file, as no blob's row names it. So a newer program says 404 to whoever goes on with that upload, and the rows go when its time is over |
| `c/p/`, `i/p`, `i/g/` | the rows | It doesn't look at them, so a pull stands still there. A newer program goes on with it. If the account was activated meanwhile, one that had no repository yet has failed; if its password has changed, it is stopped |
| `c/` | the row | It doesn't know it. The repository that a part of an import has left is a whole one for it too: it exports it, and checkAccountStatus counts it. **It activates such an account, and says nothing.** It can end the import only with a file that fits into one batch, and answers a larger one with 413. Whatever it writes there makes another commit, and then the row counts for nothing here. If it has only activated the account, then activateAccount here says with a 400 that the repository isn't whole, until something is written or a file has come. `tools/rig/halves.py` does all of this with two programs |
| `j/` | the row | It doesn't look at it, and there are no ranks: whoever wants a password hashed waits with all others. Nor does it write it, so a sign-in there brings no network in. If the password changes there the row counts for nothing here, as it names the one that it is for |
| `w/<name>` | `hash` begins with `hmac-sha256:` | It takes such an app password for a wrong one. It lists and revokes it, and its sessions go on. One that is made there has a slow hash, so nobody signs in with it here; it is listed and revoked too, and its sessions go on ("App passwords") |
| `p/` | begins with `yubikey:` | **It takes each password for a wrong one, so nobody gets in by the password alone.** That is what these letters are for. App passwords and sessions go on. A new password there writes the row without them, and is enough there by itself. Here the row `y/` still wants the touch, and the next start puts the letters back and ends what began there ("YubiKeys") |
| `g/of` | the row | It doesn't know it, and leaves it. **So there an agent is an account like any other**: "Agent accounts" says what it can do meanwhile. It goes with an account that is deleted there |
| `y/`, `f/<account>` | the rows | It doesn't know them, and leaves them. They go with an account that is deleted there, but for `f/<account>`. The operator's list here leaves that out if there is no such account |
| `l/` | the row | It doesn't look at it. It asks all relays with its first event, as it always did, and that isn't in the row. So this one may ask them once more than it otherwise would |
| `o/` | the rows | No method takes an app's token there, whatever they say. It leaves them, and they go with their account if that is deleted. A new password there raises the `epoch`, which ends the grants here too. With `DIAMONDBACK_OAUTH`, which is off if nobody sets it, it writes the same rows in the same way: an app can refresh there, and goes on here (OAUTH.md). It doesn't know `signer`, so it asks an app that signs for no signature, and ends it after two weeks. If it has refreshed such a grant the row lacks that here too, and the app isn't asked again until those weeks are over. The same for `asked`: after a refresh there an app keeps what its permission sets had, and hears of no change in them |
| `s/<jti>` | `first` | It leaves that out, so the session has a new count of its refreshes here |
| `m/<purpose>` | `seed`, `first` | It leaves them out, so the next mail has another code |
| `a/` | `epoch` is the time at which the last one ended. It begins with 0, or with a time if the owner brought the DID or the data were restored once | It is a number there too, and that one adds 1 to it |
| `a/` | `looked` | It leaves that out when it writes the row, and by that the next start here sees that it was there. If it has changed the epoch too, the sessions, apps and app passwords of an account with YubiKeys end ("YubiKeys") |
| `s/j/` | `raises` | Its own `restore` and `renumber` leave that out, as they raise no epoch far enough. Then the sessions and apps of accounts with YubiKeys end at the next start here, and app passwords that may have been made there since |
| `a/` | `invite` | It leaves that out when it writes the row. Then getAccountInfo has no `invitedBy` here, but `uses` in getInviteCodes still has it |
| `s/j/`, `s/a/`, `s/f/`, `s/u/` | the rows | It doesn't know them. The accounts of `s/u/` stay taken down there, and nobody is told of them. A cursor from the range that was lost is one from the future there, or gets events and no word. It tells nobody of the accounts, and this one goes on with that when it's back |
| `k/a`, `k/h`, `k/i/`, `k/r/`, `k/next` | the rows | It doesn't know them, and leaves them. An operation that the directory has got and our rows know nothing of stays so until this program is back: `finish` takes it up at its start. Until then such an account has the old key or handle there, as it always had with that program |
| `k/sign` | may be another key than at the sign-up | It reads it each time, so it signs with that |
| `v/` | the rows | It writes none for the codes that it makes, so getAccountInviteCodes leaves those out here. disableInviteCodes finds them all the same |

**In memory only**: DID documents (10,000, stale after an hour, dropped after a day), DIDs and handles that there was nothing for (10,000, for a minute: "What a stranger can have us ask"), rate limits, and holds.

### Which clock

Somebody may set the clock, back or forwards, or it was wrong when the machine started. **What the process waits for, counts or remembers goes by `clock::steady_ms`** (`turn.steady`), which goes on as time does and which nobody sets: limits, holds, pauses between mails, places for uploads,
documents of DIDs and apps. By the clock, a limit of five minutes lasted for an hour and five minutes once a clock that was an hour ahead was set right. `RateLimit-Reset` is said by the clock, as clients read it by theirs. The store waits by the same time (`Options::steady`).

Rows, tokens and events have the clock's time, since nothing else means anything after a start. So two things can be wrong when a row is looked at: the clock that has written it, or the one that says what time it is now. A row whose time is too far ahead may be from a clock that was a
year ahead, or it is a minute old and the clock is behind now. Nobody can tell which. So it depends on what comes of it:

- **What can be done once too often is done** (`clock::has_come`): another try, another mail.
- **What removes something, or lets somebody in, waits** (`clock::is_over`, `may_go`). `now_ms` notices when somebody has set the clock by a minute or more. After that nothing of a kind is over until the process has seen the clock go on by itself for as long as that kind lasts, and the same holds for a
  row that is too far ahead. For what somebody may still need, that also begins with the start, and takes six hours at most: whoever stops the server to set the clock right leaves rows that look older than they are.
- **What only tidies up** (`clock::is_past`: sessions, grants and apps that ran out) leaves everything for a day after somebody has set the clock.
- **What is good for minutes isn't** (`clock::is_good`): whoever has a code asks for another one.

No row gets another time because of a doubt. It would be the time of a clock that nobody knows to be right.

| Row | If the clock was a year ahead when it was written | If the clock is behind now, and the row is right |
|---|---|---|
| a next try, or to say it once more: `g/`, `w/`, `y/`, `k/a`, `k/r/`, `z/t/`, `z/y/` | due at once | tried once more than it should be |
| what another server has to hear (`z/t/`, `z/y/`) | tried until the process has seen a day go by, or three, and four times at least | the same |
| a sign-up's DID that has no account (`g/`) | its end goes out ten minutes after that was noticed | nothing, for ten minutes: the sign-up may be under way. One of an earlier process isn't, and goes on at once |
| an operation that was sent (`k/i/`) | asked at once what became of it | the same. Whoever is still at it holds the DID, and that keeps others away |
| when a relay was asked (`l/`) | it is left out at the start, so the relay may get up to 8 requests more in that hour | it is longer ago, so the relay may be asked at the first event |
| an upload that no record names (`b/`) | stays until the process has seen six hours go by | stays. Its post can still come |
| a repository that comes in pieces (`i/u`, `c/u/`) | goes on, and stays until the process has seen a day go by | the same |
| a credential that was revoked (`z/x/`) | the same, for an hour | stays. And as long as there is a row the credential is refused, whatever time the row says |
| a writer who was removed, a space that was deleted (`z/w/`, `z/s/`) | the same, for three days and for seven | stays, and its syncers can still hear of it |
| an import into a space (`z/g/`) | what is left of one that never ended goes after six hours | goes on |
| a syncer's place (`z/n/`) | it hears that its time is over, and comes again | the same. While there is a doubt nobody takes its place without telling it |
| a space that is in the place of a deleted one (`since`) | for an hour nobody gets a credential that is good, and then they do | credentials of the one before stay refused |
| a change of the address (`Clock::Runs`) | the 72 hours begin when that was noticed | they go on. If a takedown comes meanwhile, they begin anew when it ends |
| a code from a mail (`m/`), a sign-in that an app has begun (`o/q/`) | too old, and whoever has it begins anew | the same |
| sessions, grants, apps (`s/`, `o/g/`, `o/a/`) | good for a year longer, until the account's epoch changes | nothing is removed |

And if the clock is far *ahead* for a moment and the rows are right, nothing goes either, since that is noticed too. The store does the same with its events (crates/store/DESIGN.md, "Which clock"), and a consumer that comes back in such a moment gets those that it would have got (`Consumer::limit`).

**One-time tokens** (`oauth/once.rt`, `oauth/used.rt`) are remembered for as long as they are good by the time that passes, also if the clock is ahead for a moment. The nonces of proofs go by that time alone. Tokens are refused if they are from before the start, and when that was is counted back from now, so a
start by a wrong clock refuses nobody for longer.

**Revs and keys:** `Tids` begins anew if the clock was set back by more than a minute. Else all accounts would have had revs from the future until the next start, and relays take no such commits. Whoever wrote while it was ahead goes on from the rev that they have, and isn't heard until the clock comes there
(docs/PUBLIC.md, "If the clock was wrong"). The log says when the clock was set, and by how much.

What this can't mend:

- A clock that is far ahead when the server starts, or that stays ahead: what has an end is over then.
- While the clock is behind, tokens that were over are good again, as at every server. One that is good once can then be used again if it was used in the time that the clock shows for the second time.
- A server that is started more often than every three days, on data from a clock that was far ahead, keeps such rows until the clock comes there. They take some room, and nobody waits for them.

### Uniqueness, and holds

`Batch.expect` names the `h/` and `e/` rows as they were read, so of two batches for one handle one gets Conflict, and on its next run finds the handle taken. That is enough for the store. It isn't for
PLC: the loser would already have published a DID. So whoever wants a handle or an email also **holds** it in memory (holds.rt), from before the first read until the answer: a second request for it gets "Handle already
taken" at once. A hold is a value in the driver's job and is let go when that is dropped, which happens on every way out: answer, fault, full lane, bound, client gone, time over. updateHandle and updateEmail take the
same holds, as will the admin's versions. `plc/<did>` is held by whoever changes a DID that is there, `import/<did>/<epoch>` by importRepo, so that one that somebody began with an older password is in nobody's way, and `count status/<did>` and `count blobs/<did>` by checkAccountStatus and listMissingBlobs in their lane. A hold is a courtesy to PLC and never a permission: the rows decide.

A sign-up with an invite code also holds one of the code's uses, so that of ten with a code's last use one goes to the directory. A name can have several holders then: as many as the row has uses left. Whoever gets one reads the
row again (`Turn::hold_one`), since a use that was spent and let go in between is in neither number. A hold ends with the commit, with the job, or a minute after its job last ran.

### App passwords

One for each program that somebody lets into their account (apps.rt). It has 80 random bits that the server draws, and nobody can choose one.

- **Its row has an HMAC-SHA-256 of it and of the account's DID, and no slow hash.** The key comes from the session secret (`HMAC(session_secret, "app passwords")`). So a program that signs in needs no thread that hashes, and no flood of wrong passwords keeps it out. Nor does making one.
  And a wrong password costs one slow hash and not two: before, each was hashed once more to see whether it is an app password.
  - **What a thief can do with the rows.** Without the secret, which is in a volume of its own, nobody can try a single password. Whoever has both can sign a session for anybody here and needs none. And if the secret changes, no app password is good any more. So a slow hash would protect nothing that isn't lost or safe already.
  - NIST has no word for passwords that a server draws and that work more than once. The nearest are its passwords (SP 800-63B-4, 3.1.1.2), and for those it wants a slow hash with a salt, and beside it what is done here, a hash with a key that is kept elsewhere. The slow one is for what people choose, since that can be guessed. These have 80 random bits: 2^79 tries on average, or 870 years
    with a thousand graphics cards that do 2.2 x 10^10 SHA-256 a second each. The passwords of one account have the same DID in them, so one try counts for all: any one of a hundred takes some 9 years. For another account it counts for nothing. All of that begins only with the secret.
  - The rows have more that is worth stealing than these passwords. The account's signing key is there as it is (`k/sign`), and whoever has it can speak for the account to other servers. What the rows alone don't give is a way to write here.
  - **Another session secret ends all app passwords**, as it ends all sessions and the codes in mails, and people have to make them anew. There is one secret, and no older one for a time of change. So it changes only if somebody may have it. A copy of the data that starts without the secret from before is the same (docs/PUBLIC.md has how to copy it).
  - Older programs of this server had a slow hash with one salt for each account. With a row that one of them has made, also on a way back, nobody can sign in here, and whoever has a program that signs in each time has to make a new one. If those still counted, a wrong password would need two hashes for them, and the time would tell which name has one.
    Sessions that began with them go on, and they are listed and revoked as all others. The list has nothing where it could say so (its lexicon has a name, a time and whether it is privileged, and the name is what a client sends to revoke it).
  - An older program takes a new one for a wrong password. It lists and revokes it, and its sessions go on there (`what_an_older_program_makes_of_one`, apps.rs).
- **What its session may do is in the token's scope**, `com.atproto.appPass` or `com.atproto.appPassPrivileged`. `Auth::Owner` in route.rt takes neither. What else such a password must not reach: "The way through to other servers", and prefs.rt.
- **It confirms no address.** Ten wrong codes end the right one, and five requests use up the owner's mails for an hour, so any program with an app password could else keep the owner from it for as long as it likes.
- **One that is revoked takes its sessions along** though their rows stay: refreshSession looks for the row of the app password each time, and compares its `mark`, a digest of the hash. Without that, a new one with the old name would give the old sessions back.
  The rows go when they run out, a few with each new session (`tidy`). Its access tokens end at once too: the next section.
- **An access token from before doesn't make one.** No method takes such a token (the next section), but here it would matter most: what a thief makes of it would last.
- **createAppPassword writes the account's row again**, as it is. So of two that make the 100th one has to look again. And so has a reset that is about to end them all.
- **A new password by mail ends them all.** Whoever got at an account makes one first, and it would else outlive all that the owner can do about it. The mail with the code says how many there are, so
  somebody who only forgot their password can still leave it. That is the number when the code was made. One that is made while the mail is on its way isn't in it, but it goes as well. A mail for each would be worse: whoever has a session could
  cause one after the other until the request fails, and the owner would never get a code. No mail goes out after the reset. If there is one some day, it should say so too.

### Access tokens from before

A new password by mail, a takedown and its end give the account another `epoch`, and that ends all sessions. An access token is good for two hours, and it may be the one that somebody stole. So it carries the epoch, unless that
is 0, and **no method takes a token with another one** (`auth::access`, which every token of a session goes through).

- At first only the methods for the owner looked at it. With a token from before, a thief could still write records, change the handle, remove the owner's new app passwords, and get tokens for chat and for other servers, which work for an hour themselves. One
  rule for all methods closes these and whatever comes later, and there is no list to keep.
- It costs a look at the account's row for each request with a session. Most methods look at that row anyway.
- **A request that is under way when the sessions end writes nothing any more.** `auth::access` notes when it saw the row (`Turn::session`), and each batch of that run expects the row to be the same since (`Job::submit`). If it isn't, the handler starts again, and
  the token is refused. So it holds for every method that writes, whatever it expects itself, and also for the moment between the look at the token and the method's own look at the account. What only reads needs none of this: an answer that was right when the
  sessions ended could have come a moment before. Nor does a request that goes on to another server. Its token lives for a minute.
- **The account that the token was checked with goes on to the method** (`Turn::checked`), if that asks for it with `account::own`: those that write records, getSession and the preferences do. Before, each of them read the row two or three times. A method that has waited for something or holds a name takes
  `account::find`, as the row may be another one by then.
- **A service token for this very server** (`aud`) is such a token too. getServiceAuth makes it for up to an hour, so that a service can upload a blob for somebody, for instance. It has the epoch as an access token does (`service::sign`), that of the session that asks and not what the account has a moment later, and all that is said here holds for it:
  `auth::proven` compares it if the token was signed with the key that only we have for the account. Without that, whoever had the session of the moderation service, if that has its account here, could take accounts down for an hour after its new password. What
  another server signed says no epoch and needs none, as those sessions aren't ours to end; nor does what the moderation service signs with its own key (`#atproto_labeler`). Tokens for other servers don't say an epoch either: it's nobody's business there. If an app
  asked for the token (OAuth), it names what that app was allowed (`grant`), and ends with that.
- **Who revokes an app password ends its access tokens, and no others.** The epoch can't do that, as it ends all sessions. So the access tokens of such a session say
  which one it was, in a claim `app`, and `auth::has_app` looks for that row as `has_session` looks at the epoch. Service tokens for this server say it as well, and here too a request that is under way writes nothing any more (`Turn::grant`). The
  claim has the `mark` and not the name, which may have 1,000 bytes and is another one's later. That is 33 letters more in each token of an app, and one more look at the store for each of its requests, of 1.3 us.
  - The row is written with the first session (`apps::mark`), in a batch that expects the app password's own row, and whoever removes that one removes both, whether or not they saw the mark's. So of a sign-in and a revocation at the same time, either the
    sign-in begins anew and is refused, or its token ends with the rest. Only the first session writes it: a write is a change, and whatever the app has under way would begin again.
  - If the app password's row can't be read any more, nobody knows its mark. Then all marks go, and the account's other apps refresh once.
  - **At the update** the access tokens of all app passwords are refused once, since they don't say it, and the app gets a new one with refreshSession by itself. A service token for this server from before says nothing either. It can't be told from one that the
    owner's own session got, so it's good until it runs out, within the hour.
- **Refresh tokens** don't say an epoch. The session's row does, and refreshSession compares that one with the account's, in a batch that expects both rows. So no session from before gets a token of the new epoch. It answers 400 `ExpiredToken`, or 401
  `AccountTakedown` during a takedown. deleteSession takes any refresh token, as in the reference, and says 200: an app that signs out has to hear that it's done. All that goes is that session's own row.
- A token without an epoch counts as one of epoch 0, and is refused as soon as the account has another. No clock is compared: the time in a token has whole seconds. Older programs never wrote an epoch into a token. So after an update from one of those the
  access tokens of an account that had a takedown or its end earlier are refused though their session goes on, until the app refreshes, which it does by itself at this answer. Nobody has to sign in again, since the sessions' rows have always had the epoch.
- **An account whose owner brought the DID begins with the time, in milliseconds, and not with 0.** This server may have had one for that DID an hour ago: somebody moved away and came back. The tokens of that one name the same DID, and with 0 they would be
  good again. An earlier account began with a time before that, or with 0, and no sessions are ended a thousand times in a second. To go on from what the last one had would do too, but then the server would have to remember everybody who ever left. So would
  the account's number in the token, but that would end every token there is once, at the update. A DID that we make is new, so its account begins with 0, and its tokens look like the reference's.
- The answer is what refreshSession says to such a session, 400 `ExpiredToken`. So an app refreshes, hears the same, and asks for the password. It comes before the scope is looked at: "Bad token scope" tells an app nothing about its session, and one that had signed
  in during a takedown would hear only that at most methods once it had ended, for up to two hours.
- An app's token (OAuth) has no epoch in it. Its grant has (`o/g/`), and is read at each request, so all of this holds for it as well, with the same comparison (`Account::still_has`). It is refused at every method at once, with 401 `invalid_token`, by which the libraries know that it's over.
  `Job::submit` expects the grant's row to be the same too (`Turn::grant`), so an app whose access somebody ends writes nothing more either, though the account's sessions go on.
- **What an app does with its own keys ends nothing by itself.** A key that it took out of its list (`jwks`) refreshes nothing as soon as we have the new list, after 10 minutes at most. So a stolen one is worth no more than the access tokens that it got, which last an hour. But the grants stay. We hear of a removed key by a refresh that is signed with
  it, and that comes from the thief, or from an app whose list is empty or wrong by mistake: one slip in its setup would sign out all of its people on this server. An app that wants the grants gone revokes them, or refreshes them with another of its keys (OAUTH.md, "Clients that sign").
- While the account is taken down it is 401 `AccountTakedown`. **Whoever wants to appeal or to leave then signs in with `allowTakendown`**, and that session can do both: createReport and `tools.ozone.inbox.*`, and requestPlcOperationSignature, signPlcOperation
  and a token for createAccount elsewhere. A session from before can't, as nobody knows whose hands that one is in.

### Codes in mails

A code (mail.rt) has the reference's form, ten characters of base32: 50 bits. It works once, for 15 minutes after the last mail with it, and for an hour after the first at most.

- **What is stored** is a MAC of the purpose, the account's address and the code, with the session secret as its key, and nowhere the code. So whoever gets a copy of the data has no key to an account. A plain hash wouldn't do: 2^50 are
  few enough to try. The secret is in the environment and not among the data. If it changes, codes that are on their way stop working, as sessions do.
- **It counts only for the address that it was sent to.** Otherwise somebody with a session could ask for a code at an address of theirs, give the account another address while that mail is on its way, and confirm this one with
  the code from the first. For the same reason the code itself is made from random bytes *and* the address: a run that finds another address mails another code.
- **While a code works, the next mail for the same purpose has the same one**, so nobody ends a code by asking for another. If each request replaced it, whoever has a stolen session could see to it that the owner's is never good for
  longer than two minutes. The row has the random bytes that it was made from (`seed`). They are no key either: the rest is the session secret.
  - **How long it lives**: each mail begins its 15 minutes anew, for an hour after the first mail with it at most (`LIFE`). So a request in the last 15 of these gets a new code, or its mail would say 15 minutes and be wrong. That ends the one from before.
    So somebody with a session can end the owner's code in this way once in 45 minutes, if they know when, and the next one is good for as long again. The other way is ten wrong guesses. A new password ends both.
  - **A new mail doesn't make wrong guesses forgotten.** They count by the code, for an hour from the first look at it (`Limits::may_learn`), and it can't live longer than that. So there are ten at each code, whatever anybody asks for.
  - There is a new one after it was used, after ten wrong guesses, after 15 minutes without a mail, and for another address. A mail that is on its way while its code is used, or while the operator sets the same address anew, is followed by one with a new code, since the batch expects the row too.
- **It is used once.** The batch that uses it expects its row as it was read, so of many requests with one code one gets through, and the others find none when they run again.
- **Ten wrong guesses end it** (`Limits::may_learn`, in memory). The count and the answer are under one lock, so a thousand guesses at once get ten answers too. After that the right code is "expired" as well, and the
  next one has ten of its own. Whoever guesses at an account's code has a session or the right password: sign_in and deleteAccount look at the password first. So no stranger can use up the guesses and keep somebody out.
- **Codes for a new password are different**, since they come without an account and without a session. Everybody may guess, and a wrong one is wrong for all, so there is nothing to count but each client's requests (50 in 5 minutes). It
  is enough: with 1,000 codes waiting and 10,000 guesses a second, the odds that one is hit within its 15 minutes are 1,000 x 10,000 x 900 / 2^50, or 1 in 125,000. A count for the whole server would make that smaller, but
  then 70 addresses could keep everybody from a new password for as long as they like, which is certain and cheap.
  Each mail has a code of its own, so no later mail makes one last longer than 15 minutes, and none comes near the hour. And since nothing counts by the code, a mail can't make anything forgotten: the next one gives a client no more guesses.
- To find the account there is a row of owner 0, `r/<name>`. `name` is a MAC too, of the purpose and the code but not the address, which nobody knows yet at that point. The account's own row says the rest.
- **Everybody can ask for a new password for anybody.** So a new code doesn't replace the others: the one that somebody is typing stays good. There is a pause between two, so that makes 8 at most. When one is used all of them go.
- **A new password ends all that were mailed before it**, the owner's as well as the operator's, and also one that isn't written down yet as its mail is just on its way. That job has to run again, as the account's row has changed. For these codes the `epoch` is
  among what the code is made from, so it finds another one and mails that. The one that is out never counts. (A takedown changes the `epoch` too, so then another mail follows as well.)
  An older program mails nothing then and writes the first one down, which then counts under the new password. A code's row says nothing about how the code was made, and is as before. So one that was mailed right before an update, or before the way
  back to an older program, counts as long as it would have.
- **After a new password the address counts as confirmed.** The code came from there, so it's true. And it has to be written down: an address that isn't confirmed can be changed without a code by
  any session, and with another address a thief could ask for another password.
- An unknown address gets a 400, as in the reference, which tells who has an account. createAccount tells it anyway, with "Email already taken".
- A new address removes all codes of the account, a deletion the `r/` rows with it. If the operator sets the address that the account has already, a code that is just being written down may go on working: it went to the mailbox that the operator means.
- A code that comes with an app password isn't looked at. Such a password needs none, and whoever has one could use up the ten guesses, and so keep the owner out of an account that wants a code.

**No address gets two mails for the same purpose within two minutes** (pauses.rt). Somebody with an account can give it any address, so the mails may go to people who never heard of this server, and `mail::send_code` is the only way to
send a code.

- The pause is by the address and not by the account, since an account can have another address a moment later, and an address can be passed on from one account to the next. For a new password it is by the account too: nobody needs a session
  to ask for one, so no other limit would keep one account from going through a list of addresses. That leaves 30 mails an hour for each account, all to different people.
- It is by the purpose as well, and a warning has its own (below), which only makes it later. With one for all purposes a stranger who keeps asking for a new password for somebody would keep that person from signing in with a code.
- It begins before the mail goes out, in memory. A mail server may have the mail and say so too late. Then there is no code, the request is a 500, and the next one is within the pause. Only if not even the egress proxy was reached does it end
  at once.
- One request sends one mail. What it says is written once, in the first run (`the words of a mail`), so nothing that changes meanwhile makes another one of it, such as the account's name. Nor does a change between a run's look at the account and the one at its codes: then that run goes by the codes from before, and the next one by all that is new (`mail::known`). If the account gets another address while the mail is on its way, the job runs again and finds that address, but a job that has a pause gets none for another name, so it ends with the 429. Otherwise one request
  with a change at each mail would do for eight.
- A code that is used ends it, since that mail was wanted: whoever signs in on two devices one after the other doesn't wait. So does the right code of a request that comes to nothing after that, as the new address is somebody else's, for instance, or as something else changed the account at the same time: whoever has the code has read the mail.
- Within the pause the answer is the usual one if the code in the last mail works, also if that mail came of a request that wrote nothing in the end but had the same code as the one before, or if somebody else's request is just sending one (`Known::UnderWay`). A row says of itself whether it is for the address that the account has now: one whose mail was on its way while the address changed isn't, and stays (`mail::known`). Otherwise it is a 429 that says to wait two minutes: the code was used up by wrong
  guesses, or the last mail has one that was never written down, or it is gone with a change of the address, or nobody knows whether the mail arrived.
- There is room for 10,000 pauses. When that is full nobody gets a mail until some have ended. To forget one instead would be the way around it. After a restart there are none, but the row of a code that still works says when its last mail went out, and for two minutes from then nobody gets another (`Known::UnderWay`).
- It goes by the address as it is written, in small letters. `x+1@` and `x+2@` are two addresses, though most mail servers put them into one mailbox. If they were one here, somebody could give an account of theirs `x+1@`, keep asking,
  and so keep the owner of `x@` from a new password.

### YubiKeys

What an owner sees is in docs/SURFACE.md, "YubiKeys". `yubikeys.rt` has what is common to all ways in, `oauth/touches.rt` the page, and `crates/factor` the decision, which is proved ([its DESIGN.md](../factor/DESIGN.md) says where the proof ends).

**One function.** `yubikeys::decide` gathers what is known: which password was right, the account's keys, whether the settings are there, whether there were too many wrong codes, and what was sent. `factor::decide` says what comes of it. If it wants Yubico's word, that is fetched and the same function decides again.
What lets somebody in is a `Pass`, which has no public constructor. A new session, a grant and the ticket of a list can't be made without one, so whoever writes another way in can't forget to ask. These are all the ways in, and all other uses of the account's password:

| | |
|---|---|
| createSession, OAuth's page, its list of apps, the page for the keys | `session::sign_in` or the same steps, and so `yubikeys::decide` |
| createAccount | the pass of an account that isn't there yet (`of_new_account`) |
| refreshSession | needs a refresh token of a session that began with a pass, in this `epoch` |
| resetPassword, and the administrator's updateAccountPassword | write another password, and keep the keys. They let nobody in |
| deleteAccount | the password and the mailed code, and that is only sent to somebody with a full session. No touch |
| updateEmail, requestPlcOperationSignature, createAppPassword and all that "owner" stands at | a full session, which has taken a touch |
| an app password | goes on without a touch, and gets what it always got. It opens neither of the pages |

**Used once.** A code has a count in it that only Yubico can read, and that grows with each touch. The pass has the count, and `yubikeys::spend` writes it in the batch that makes the session. That batch expects the row as it was read. So of two sign-ins with one code at the same moment the second finds another row, decides again, and hears that the code was used, even if Yubico had called it new for both.

**The question to Yubico** goes through the egress proxy like all others, by `Turn::fetch`, so no thread and no lock waits. It has 6 seconds, and 64 places of its own, 8 for a client: only somebody with the right password gets that far, and strangers who keep the other places busy can't keep an owner out. An answer counts only with Yubico's signature, for this code and this question's nonce.
All else is a 503, and the log says why at most once in a while, never with the code or the URL.

**Wrong codes.** 10 in 15 minutes for the account, its `epoch` and the client's address. There is nothing to guess, as a code has 128 bits that only the key can make. So the limit is only there to keep somebody who has the password from having us ask Yubico all day. It goes by the address so that such a person can't lock the owner out. It is in memory.

**Why the first key ends all sessions and grants.** Somebody adds a key because the password alone isn't enough for them any more, perhaps because somebody else has it. A session or an app that began with the password alone would go on for months otherwise, and could make app passwords and ask for the code that moves the account away. So the account gets another `epoch`, as with a new password.
**App passwords stay**, as they are there for programs that can't ask for a touch, and each was made by somebody with a full session. Their sessions end, and the programs sign in again by themselves. The page says how many there are, and to revoke those that nobody needs. Another key ends nothing: what is there began with a touch.

**Why a key that goes ends them too.** It may have been stolen, and whoever has it and the password may have a session, an app, or the page for the keys open. No session says which key it began with, so all of them end (`end_what_began`), whoever removes the key and whether it is the last or not. The page that removed it gets another ticket for itself. A thief with a full session may have made an app password too, and those stay, so the page and `pds yubikey` say to look through them.
What was mailed goes as well, but for the way back to an address from before, which is in the account's own row.

**After an older program.** One from before there were YubiKeys writes a new password without the mark, and there that password is enough by itself. Whoever got it by a mail that they had no business reading has a session then, app passwords, and apps, which would all go on here for good. So `mend` looks at the start, before the server listens, at each account that has keys (`f/`), and if its password has no mark, one batch ends its sessions, apps, app passwords and mailed codes, and puts the mark back. Nothing says what of it is the owner's own, so nothing is spared.
Two more things say that such a program was here, and nothing would say it in the password:

- **It has given the account another epoch.** Say the data went back to a copy, and somebody has tokens from the server that went on without it. The oldest program adds one to the `epoch` with a takedown, a second one with its end, and then such a token fits, though no password has changed. Whoever has it can make an app password there. So this program writes `looked` into the row of an account with keys, which one that doesn't know it leaves out, and the epoch into `f/`. If `looked` isn't there and the epoch is another one, all ends as after a new password. With the same epoch it was an ordinary write, a new handle or an app password, by somebody who was let in, and nothing ends.
- **It has put these data in the place of others**, by `restore` or `renumber`, and ended no session with that. Then its `s/j/` has no `raises`. If the account wasn't looked at since (`looked` is less than its `to`), its sessions and apps end. App passwords stay as long as nobody can have made one without the key: making one writes the row, so none was made if that still has `looked`, and nobody else got in if the epoch is the one in `f/`. Otherwise they end too.

A program that knows of keys and not of these marks makes epochs of the time, as this one does, and leaves `f/` empty when it changes the keys or somebody signs in with a touch. Then nothing says any more what an even older one did before it. What is left is the epoch itself:

| `looked` | `f/` | | what ends |
|---|---|---|---|
| there | any | no way back since | nothing |
| there | any | a way back since | sessions |
| not there | another epoch | | sessions and app passwords |
| not there | the same epoch | no way back, or the epoch is from after it | nothing |
| not there | the same epoch | a way back after the epoch | sessions |
| not there | empty | no way back | nothing. This is the first start after an update |
| not there | empty | a way back after the epoch | sessions and app passwords |
| not there | empty | a way back, and the epoch is from after it | the app passwords that were made between the moment of the data and the epoch: all sessions have ended since, but one of these may be from before that |

An epoch that is ahead of the clock counts as one from before the way back, since the clock was wrong when it was written. **Three things stay**: a new password, a takedown or a `renumber` by that program in the middle gives another epoch too, and nothing tells it from the oldest one's with that one's after it. So it costs the owner their app passwords, though nobody got in. If these data went back by an older program at any time, a change of the keys by the one in the middle costs those that were made since, as nothing says any more that this one had looked. A copy that somebody puts back by hand, without `renumber`, leaves no `s/j/`, nor does `deploy/quick back` for a server without a backup. If the oldest one was there then, and `f/` was empty in the copy or is by the time that this one starts, there is no sign at all. And if a clock was ahead when an epoch was written, and is right again before the start, a way back in between looks as if it were older. Accounts without keys aren't looked at: who gets in there with the password alone needs no old token.
The batch is on the disk before the next account's turn, and before anybody is served. A kill in the middle leaves the others without the mark, and the next start finds them by that. The log names an account before the batch, since nothing would say it after one: a kill in between has it said twice. It goes by what is there and not by what happened, so it is the same after two changes, after a restore of such data, and each time that somebody goes back and forth. If it can't be written, the server doesn't start.
If something of the account can't be read, or if `y/`, `p/` or `a/` isn't there though `f/` lists it, nobody knows whether anything has to end. That is no reason to keep all others out, so the server starts, and that account is **shut** (`Server::shut`): whatever finds an account by a name, a number, a token or a ticket gets a 503 (`account::is_open`), with a word that doesn't tell strangers what the account has or what is wrong. The files may be back a moment later, or a disk may read once more what it couldn't, and nothing has looked at the password by then. So it stays shut until the next start. listRepos has it all the same, if its row can be read. An account whose row can't be, shut or not, is left out of listRepos, getAccountInfos and the count of recountSpacesMigration's keys (`account::or_left_out`), and `GET /operator/yubikeys` has it with `unreadable`: none of these lists may end for all because of one. The log says so once a day.
**It can't take back what was done there**: an address that was changed, a handle, posts, or an operation that the PLC directory has. An address that was changed without a code is held as always, and the one from before still has its way back. The log says to look.

**Yubico's host is for these questions alone.** Strangers have us ask at hosts that they name: an app's `client_id`, a handle, a did:web, a service, an old server. With `api.yubico.com` they would ask in this server's name there, and take the places that are kept for touches. So `Question::is_touch` says whose a question is, and only `yubikeys::ask` sets it. The places go by that and not by the address, and without it no question goes to that host (`is_theirs`: `Turn::fetch`, `proxy::origin_of`, `did::question`).
The egress proxy can't tell who asks. It lets out one path there, only with a query, and no redirect leads to it.

**A row that can't be read** is never taken for none: the sign-in is a 500, and the log names the account. The same goes for a password with `yubikey:` in front and no row `y/`. The operator can remove the keys, and nobody else can. That is until the next start, which shuts an account that lacks a row: then a restore helps, or the operator deletes the account (`account::to_delete`). Nothing else goes through there, and no command opens it.

**What stays, and has to be known.** Whoever knows only the password of an account that has no key can add one of their own, and then the owner's own password lets nobody in until the operator removes it: a new password by mail doesn't help, as it does with a password that was stolen. No mail tells the owner. Such a person has a full session anyway, but what they can do for good with that takes a mailed code. And Yubico decides: whoever has its signing key for this server, or Yubico itself, can confirm a code that was never touched, but only together with the password.

### An address that changes without a code

An address that nobody confirmed can be changed with a session alone: it may be mistyped, and then no code would ever arrive. So whoever has a stolen token could give the account an address of theirs, and with codes
from there take the DID, the password, or the account's end. Therefore such an account is **held** for 72 hours (`Account::readdressed`, rows.rt), and the address from before is warned (warnings.rt).

| While it is held | |
|---|---|
| requestPlcOperationSignature, signPlcOperation, requestPasswordReset, resetPassword, requestAccountDelete, deleteAccount, and turning on the second factor | refused with a 400 that says until when (`Found::trust_mails`). The second factor too, or the owner's own password wouldn't let them in any more. requestPasswordReset says it for the address from before too, so that its owner hears why no mail comes |
| confirming the new address, changing it again | as always. Neither ends the time. Each change without a code starts it anew |
| the address from before the first of these changes | stays with the account. Nobody else gets it, and signing in with it works. No mail goes there but the warning |
| updateEmail without a code | 5 times in an hour and 15 in a day for each account, held or not, since each causes a mail |
| requestEmailUpdate | says that a code is needed, also for an address that isn't confirmed, for one that is over the limit, and if no mail can go out. Otherwise an app wouldn't ask for a code, and the owner couldn't enter the one from the warning |

**The warning** goes to the address that the account had right before the change, each time. If that is the one from before the first change, the mail has a code that puts it back. It works while the account is held, once, and only in
updateEmail, so only for somebody who is signed in to the account.

**That is the point of it: the code alone must never be enough.** The old address wasn't confirmed, so it may be a stranger's because of a typo. If a code there gave them a new password, whoever corrects a typo would hand their account to that
stranger. As it is, the stranger has the mailbox but no session, the thief has a session but not the mailbox, and only the owner has both. An "undo" link that works by itself would be the same mistake.

- With the code the old address counts as confirmed, the account is free, and all other codes are gone. Then requestPasswordReset works at once, and the new password ends all sessions and app passwords, the thief's too. With another `email` the code is refused.
- The code isn't stored. The row has a random seed (`undo`), and the code is made from that, the address and the server's secret. So it is written with the change, every mail to that address has the same one however often it goes out, and a copy of
  the data has no code. A server that starts with another session secret no longer takes it, as with sessions and all other codes. The seed stays as long as the account is held, however often the time starts anew.
- Wrong guesses at it aren't counted. The thief has a session, so ten of them would take the owner's way back. And the right one gives nobody but the owner anything: it puts the owner's address back.
- When the time is over the old address is free. No job does that: whoever finds its row looks at the account that it names, and at the time. Each batch that begins the time anew writes the old address's row again, so nobody gets it at that
  moment (`move_addresses`).

**When the 72 hours begin.** A warning that never went out warns nobody. So they begin when the mail server has taken it, and until then the account is held without an end.

- updateEmail sends nothing itself. It writes the row `y/<account>` in the batch that changes the address, and a thread sends what those rows say. The store calls it as soon as there is one (`on_rows`, bell.rt), and while there is any it looks every 5 seconds. So a restart loses nothing, and nobody waits for a mail server.
- Each try is written down before the mail goes out. If it isn't known what came of it, or the store takes no more, the same mail can go out twice, but not every 5 seconds. The next tries are 1, 2, 4 and up to 240 minutes later.
- While a warning is due, another change without a code is refused with a 429: with two of them one address might never hear of it. For the owner that is a few seconds.
- If the mail server says that there is no such mailbox (`no-such-mailbox`), nobody will ever read it, and the 72 hours begin at that.
- If it says no in another way for two weeks, they begin too, and the log says so. A mistyped address may never take a mail, and its account would never get a code again. Only the time counts in which it answered to this mail: not if it can't be
  reached or takes nothing from us, not during a takedown, and not while we don't run. And it has to have taken some other mail since our start, or it isn't about the address. Otherwise a mail server that was down or wrongly set for two weeks would
  open all accounts that are held on the day that it is back.
- Without `DIAMONDBACK_MAIL_FROM` nobody can be warned, so the time doesn't begin until there is a sender. Otherwise a thief could change addresses on a server without mail, wait three days, and have the codes on the day that it sends some. An
  account's address can be changed there again and again, and the first one stays with it.
- During a takedown no warning goes out, and the 72 hours stand still: the owner couldn't sign in to do anything.
- The mail names the account by the handle that it had at the change (`handle` in the row), as whoever did this can rename it afterwards. They can also rename it first, and then the owner reads a name that they have never heard of. So the mail says
  that the name may have been changed, and that it came because this address was the account's, and that there is nothing to do only for those who never had an account here. "If you have no such account" would have sent the owner away.
- The log has the DID and why a warning didn't go out, once for each reason, and never an address.

**What it doesn't cover.** Whoever corrects a typo and is robbed within the same 72 hours hears of it at the right address, but the code went to the mistyped one. And who doesn't read the warning in time needs the operator.
So does an owner who has no session and has forgotten the password: the code in the warning takes one of them, and a code for a new password doesn't go out while the account is held. A thief can begin the 72 hours again and again, so waiting doesn't help.
All of this is about the time after an address changed. Before a mistyped one is corrected, the stranger who reads it can take the account with a new password: nothing tells us that it isn't the owner's.

**What an operator can do for the owner**, with the admin's password. Nothing here says who the owner is, so that has to be settled first. The warning helps: whoever can show it, and answers from the address that it went to, reads the mailbox
that the account had before. (The log has no address, and neither has any answer: only the row `a/` knows the one from before, as long as the account is held.) Then, in this order (tests/src/accounts/rescue.rs):

1. **com.atproto.admin.updateSubjectStatus: take the account down.** That ends all sessions, no warning goes out and the 72 hours stand still. Nobody signs in while it lasts but with `allowTakendown`, and such a session can't change the address.
   **It doesn't keep out whoever reads the mails to the account's address.** A new password by mail works during a takedown too, and with a session after that they can have an operation for the DID signed,
   which no method here takes back. So 2 has to follow at once. If it isn't clear yet who the owner is, note the address that getAccountInfo says,
   as nobody knows it after this, and give the account one in the meantime that only you read. An account that is held needs none of that, as no code goes out for it.
2. **com.atproto.admin.updateAccountEmail**, with an address that only the owner reads. That isn't always the one that they had: a thief who reads that mailbox had no need to change it. It takes no code. The 72 hours are over with it, and so are
   all codes, the code at sign-in and a warning that is due. The address from before is there for the account as long as it is held. After that somebody else may have it, and then this is a 400 "This email address is already in use, please use a
   different email.", and it takes another one of the owner's.
3. **com.atproto.admin.updateAccountPassword**, with a new one that nobody has seen. It ends all sessions once more, removes all app passwords and shuts out all apps that somebody has let in. The address stays as it is.
4. **End the takedown.** Sessions, app passwords and tokens from before stay worthless, but for service tokens that are for other servers. They can't be taken back, and last an hour at most.
5. Give the owner the password, though not by the mailbox that the thief had. They sign in with the address or the DID, as the handle may be another by now. Then they **confirm the address** at once, as a session is enough to change it until
   then, and ask for a new password so that nobody else knows it. Last they set the handle once more, even if it looks right: the thief's last change of it may have reached the PLC directory in the moment when the sessions ended ("Changing a DID").

- **The address comes before the password**, or whoever reads the mails asks for a new password in between, and theirs is the one that stays. If that has happened: 3 once more.
- **Without the takedown no order is safe.** updateAccountEmail leaves the sessions as they are, and the address isn't confirmed after it, so whoever still has a session changes it again with the next request. And if the password comes first, it is
  as above.
- An owner who has the warning and the password needs only 1 and 4: that ends the thief's sessions, and then the owner signs in, puts the address back with the code, asks for a new password and sets the handle once more. If the thief knows the password too, both can sign in
  again, so all four are safer.
- It works as well when the 72 hours are over and the thief has made the account theirs, with a password, a confirmed address and a code at sign-in of their own.
- **But then look at the DID too**: `<plc>/<did>/log`, and also if the thief reads the owner's mailbox. While an account is held no code for its DID goes out. In all other cases the thief could have an operation signed until 2 was done, one
  that gives the DID keys of theirs, and no method here takes that back. Whoever has a rotation key that stands before the thief's can do it at the directory, within 72 hours of that operation.

### Agent accounts

Somebody with an account here makes others for programs of theirs (agents.rt; docs/SURFACE.md, "An account for an agent"). That one is the agent's **principal**. Two things say so, one of each: a name in the agent's DID, from its first operation on, and a record in the principal's repository. Whoever reads them believes neither alone.
Whose agent it is comes from the session, and nothing that is sent can say otherwise.

**The mark.** The account has a row of its own, `g/of`, with the principal's DID. It isn't in the account's own row, since a program from before leaves out what it doesn't know there whenever it writes that row, and the agent would be free for good after a way back and forth. A row of its own stays. Nor does the server go by the DID document, which it would
have to ask for, and which a program from before lets the agent change. If the row can't be read as one the account is an agent all the same.

**What an agent can't do** is in two places. `agents::may` stands before every handler and refuses each method of `com.atproto.identity.*` that takes a session, so one that comes later is refused too, and the two that change the address. Both ways in, a session and an app's token, go through there. getServiceAuth and createAgent look themselves.
Its principal may have a key to the DID (`recoveryKey`), and the operator can give it another handle, which leaves the declaration (`Last::rename`).

**It has no address.** So no code can be mailed, nobody gets in by a mail, and the PLC methods would have nothing to go by. What sends mails looks at the mark too (`mail::no_agent`, warnings.rt), since a program from before may have let the agent have one.

**In which order.** As for createAccount: the hash, the keys, the row `g/<did>` of the server, the genesis operation, and one batch at the end. That batch has the whole account and the commit in the principal's repository, so either both are there or neither.

| The process dies | What is there |
|---|---|
| before the genesis operation went out, or before the last batch is on the disk | no account and no record. Perhaps a DID in the directory, which the log names ("PLC operations") |
| after that | both. If the answer didn't get there nobody knows the password: the operator gives the account another one, or deletes it |

If the last batch can't be made or is refused, because the principal was taken down meanwhile, say, the DID ends as for createAccount. Two commits of the principal at once are a Conflict, and the handler runs again with the same DID. If the principal's repository can't take the record at all, the batch has the account alone, and `endorsed` is false.
The principal pays for the batch. The log says who made which agent, and never a password.

**No DID ends because of what the principal does at the same time.** One principal's agents are made one after the other: the next request waits from before its genesis operation until the one before it has ended, whatever came of that (`wait_for_turn`). After 15 seconds it hears a 503, and the directory has heard nothing. Other writes of the principal don't wait for this, and with
several clients that write without a pause they come first again and again, since a whole account takes longer to make than a post. So after 30 tries the batch has the account alone here too. With eight such clients (`tools/surface/agents_attacks.py`) that was so for 3 of 540 agents. With the line alone up to a quarter had their DID ended.

**What becomes of the principal doesn't touch its agents.** They go on when it is taken down, turned off or deleted, and the operator who wants them gone deletes or takes down each. Which there are is in its `link.ident.endorsement` records (listRecords, before it is taken down or deleted), and in the log, as "`<its DID>` makes the agent account `<DID>`". A record may lack or be gone; each agent's DID document names its principal for good.

**No YubiKey.** `/account/yubikeys` adds none to an agent (`touches::add`): its principal signs in with the password alone, and would be out. One that it has from a program from before can go there.

**An app password will do**, as at cocoon, though it gets no other account anywhere. An app that signs in with OAuth has to name the method in a scope, as for a token for createAccount (OAUTH.md). So whoever holds an app password can make agents, and these stay when it is revoked. `AGENT_PRINCIPALS` and the limit for an hour bound that. The limit is in memory, as all of them are, and holds also with `DIAMONDBACK_RATE_LIMITS=false`. A thief who uses it up keeps the owner from making agents for an hour, and from nothing else.

**After an older program.** It ignores the mark, and doesn't start before both settings are taken out. While it runs an agent can

- change its handle, which leaves the declaration;
- give itself an address without a code. With codes from there it has an operation signed after 72 hours that takes the declaration out, or its DID to another server; so can whoever can read that mail;
- have a token for createAccount at another server.

Anybody can take an address at `agents.invalid` there, and it stays theirs. createAgent goes to the AppView there, if there is one, which doesn't know it. Once this program is back the mark holds again. **It can't take back what was done there**: a handle, an address, what the directory has. No mail goes to that address from here.

### What the operator does with an account

The operator's password lets somebody do without a code, a password or a session what the owner needs one for. Each of these methods writes one batch that expects the account's row, as the owner's own do, so a kill or a change at the same moment
leaves nothing half done (tests/src/accounts/operator.rs). None of them costs the account anything (`pay.rs`), and all of them have the right of way at somebody else's account.

| | What ends or goes | What stays |
|---|---|---|
| **updateAccountEmail** | an account that is held isn't any more: `readdressed` is `None`, so the address from before is free, and with it goes the code from the warning. A warning that is due isn't sent (`warnings::forget`): it would name an address of which the operator has said whose it is. All codes that are out (`mail::forget_all`), and the code at sign-in | the sessions, app passwords, apps and the password. The address isn't confirmed. The same address once more does all of this too, so it is also the way to let an account go before its 72 hours are over. No mail goes out about it |
| **updateAccountPassword** | all sessions with their access tokens and all that apps were let in for by OAuth (both have the `epoch`), all app passwords, all codes for a new password, also one in a mail that is just on its way, and what was uploaded with these and no record names: what a new password by mail ends. No network is known any more from which somebody signed in with the old one, and that of the operator isn't either | the address as it was, confirmed or not, as nobody has read a mail there. If the account is held it stays so. Codes for something else, which take a session or the new password |
| **updateAccountHandle** | | everything. The operation at the PLC directory is as for the owner, with the same holds. The operator may give a name that is reserved, or that we would call an insult |
| **deleteAccount** | everything that the owner's deleteAccount takes: the rows, the files, the handle's and the address's rows, codes, sessions, app passwords, what apps were let in for, a warning that is due. In any state, also of an account that is taken down. If a restore has left it off (`s/u/`), or if it is shut ("YubiKeys"), nobody else hears of it, as nobody has heard of that account since and it may come back from an older moment of the backup: the answer says so, and that a second request tells everybody | the events of the account's end. The invite codes that it could give to others, and who used them: they say who came by whom, and are the operator's to turn off |
| **disableAccountInvites**, **enableAccountInvites**, **disableInviteCodes** | whether an account gets codes to give away, and the codes themselves, 5,000 with one request at most | accounts that came with such a code |

**sendEmail** takes a text from a moderation service and mails it to the owner. Only the subject and the text are made of that. A line end in the subject would begin another header, so every control character becomes a space, and the egress proxy
looks for them once more. The address is the account's own, so nobody can put one in. The text comes as HTML and goes out as plain text (markup.rt), with the target of each link in words: no picture tells its sender who reads the mail, and no
link hides where it goes. An account gets 5 of them in an hour, 15 in a day, and one in two minutes, like all mails.

**What isn't tested**:

- A token of a real moderation service. The tests and `tools/surface/admin.py` sign one with a key of their own, whose DID document a stand-in has. The reference takes the same token.
- An account whose DID isn't a did:plc, with the whole program. `an_account_with_a_did_of_its_owners` takes one through the operator's methods, but with stand-ins for the store and for the server that has the document.

### What a stolen session must not end

A new password ends all sessions, and the code for it goes to the owner's address. For whoever has a stolen session that is what to prevent, and the owner may have nothing else. So but for a change of the address, which the owner hears of, nothing
that a session can do keeps that code from working (tests/src/accounts/stolen.rs):

| What a thief can do with it | What becomes of the owner's code for a new password |
|---|---|
| updateEmail with the address that the account has | nothing changes, so nothing ends |
| another address, and back again | it ends, and the next one takes the way back: the first change holds the account, and the owner is warned at the address from before (above). Going back without the code doesn't end the 72 hours |
| ask for all other codes, again and again | it stays, as each purpose has its own rows, pauses and limits. The limit of requestPasswordReset is each client's, not the account's, so nothing that takes a session counts there |
| ask for new passwords, which takes no session | each mail goes to the owner, and all of their codes work for 15 minutes. A request within two minutes of the last mail is a 200, and its code is in that one |
| wrong guesses | they aren't counted for this code, only for each client. Ten do end the codes that take a session: for confirming the address, another address, and PLC operations. The owner gets the next one, or a new password, which confirms the address too |
| turn the account off, or give it another name | nothing. The code is for the address, and it works for an account that is off |
| change the account's row all the time while the mail goes out, or while the password is set | the batch looks again, without another hash and without another mail. After four times the account's sessions have to wait (`Job::submit`): theirs is a 503 until this request is done. See below |
| turn the account on and off with hundreds of connections, which asks the PLC directory each time | nothing: mails have places of their own among the requests to other servers ("The lanes"). Nor does anybody else notice it: an account has eight places |
| sign in with wrong passwords | nothing. That limit is by client and name |

**The right of way.** Whoever has a session can change the account faster than a request without one can write: 900 connections did it 10,000 times a second and more, and in 12 rounds two new passwords and one mail with a code came too late nine
times, each a 503. So a job without a session whose batch expects an account's row takes the hold `way/<account>` after four conflicts, and no session's batch for that account is looked at as long as that lasts, which is until the job has ended. Those that are
being written at that moment are no more than there are threads, and it has eight tries more. With that, 48 rounds of 48 got both the mail and the new password at the first request, and no change that began after the answer got through. A session can't take the
hold, or two of them could keep each other out. What it costs is a look at the holds for each write.

The code for deleting the account takes the password first, so nobody with a session alone gets to guess at it.

**What the owner needs after that** is what a session can use up as well: codes for the DID and for the account's end, a change of the address, app passwords in the place of those that ended, and the handle, which the thief may have changed 50 times
that day. And writes, to delete what the thief has posted. So these limits are each password's: the name of the window has the account's `epoch` (`by_password`, pay.rt), and a new password begins all of them anew. No session from before counts there,
as none gets that far. What takes room on the disk begins anew only once ("What an account writes", under "Blobs").

- Until then a session can use up the mails of an hour or a day for all of these but the new password. What the owner has in the mailbox stays good meanwhile ("Codes in mails").
- For uploads, imports and writes, all windows of an account together have twice as much as one. So nobody fills the disk by new passwords of their own. The others need no such end: a new password takes a code from the account's mailbox.
- What one window refuses doesn't count in those behind it, or one second of requests would do for a day, and whoever goes on asking would use up the second half too.
- updateEmail with `emailAuthFactor: false` and without a code mails the same code as requestEmailUpdate, so it counts there. If the second factor is off already nothing is mailed, and nothing counts.

### PLC operations

createAccount: check the input; hold handle and email; read `h/`, `e/`, `i/`; need the hash; draw the keys; build and sign the genesis operation (deterministic, RFC 6979); need the POST to `<plc>/<did>`; need the DID document; submit.

If the PLC call fails or times out, the answer is a 500 and nothing else is sent, as in the reference. If it succeeds and the account still can't be made, the DID is of no use to anyone and is
tombstoned. **This must never hit a DID that somebody brought**, so it doesn't depend on a condition: `plc::Published` has a private constructor. One function that makes one is `Genesis::sent`, which
takes the directory's 200 for the genesis operation that this request built, and the other reads the row `g/` that such a `Genesis` left. Only a `Published` can be tombstoned. A request with `did` never has a `Genesis`. The job tombstones when it
ends in anything but an account and its `Published` is there. The reference has the same rule as a flag (createAccount.ts, `canTombstone`).

**The directory never forgets, so neither do we** (orphans.rt), also after a crash, or when the directory doesn't answer to the tombstone:

1. The row `g/<did>` is on disk before the genesis operation goes out (`Step::Publish`), and the batch that makes the account removes it. It `expect`s the row as the job wrote it.
2. From the genesis operation until its end a job keeps its place among the requests to other servers, so the question for the document and the tombstone aren't refused for want of one.
3. The row goes when the directory has refused the operation, when it was never sent, and when the tombstone was taken. An answer of 5xx, or none, says nothing about whether the directory has the DID.
4. A thread runs `orphans::sweep` at the start and every 5 minutes. A row of this process that is 10 minutes old belongs to no sign-up that could still end well. It is **claimed** first: the claim is on disk before the tombstone goes
   out, and makes the account's batch fail. So the two can't both win.
5. If the directory is away, the next tries are 10, 20, 40, 80, 160 and then every 240 minutes later, and at each start. The log has the first failure, each change of the answer, and the end. The directory refuses a tombstone for
   a DID that it doesn't have or that has ended with the same 400 as any other, so after a 4xx we ask for the document: 404 and 410 are an end too.

| The process dies | The next one |
|---|---|
| before the genesis operation went out, or after it | names the DID in the log |
| after the claim | ends the DID, however much later |
| after the tombstone | hears that the DID has ended, removes the row |

**A copy of the data looks like a crash at the same moment**, and nothing in it can tell which it is. A row that is claimed is right in every copy: no account was ever made of it. One that isn't may be the DID of an account that was
finished right after the copy, on the server that went on. The end of a DID can't be undone and takes somebody's identity, while a DID that is left over costs nobody anything. So each row has the name of the process that wrote it
(`Server::process`, random), and only that process claims it. No time is safe instead, since a copy can be started a second later. To ask the server's public name whether there is an account wouldn't help either: where a copy takes
the server's place, it would ask itself.

What another process left is in one line of the log at each start, with the setting that ends it: `DIAMONDBACK_END_DIDS=did:plc:...` (with commas between several), for an operator who knows that the data are no copy. That works only for
DIDs that have such a row, and no account here. Unless `DIAMONDBACK_PLC_WRITES=true` nobody gets a new DID here, and nothing is claimed or sent: every operation takes a `plc::Writer`, and there is none.

### Changing a DID

updateHandle, signPlcOperation and submitPlcOperation (directory.rt; the operations are in plc.rt). A mistake here can take somebody's identity for good, so this is what holds:

- **Nothing is signed or sent without a `plc::Writer`**, and there is one only with `DIAMONDBACK_PLC_WRITES=true`. The DID is always that of the session, never one from the input.
- **An `Update` comes only out of a `Last`**, which is what the directory says *now* that the DID's last operation is. It names that one by the CID that we compute over all of it, so an operation with a member that we don't know can't
  be followed: "can't be read", and nothing is signed. A signature of ours is therefore good for one DID and one moment. No code path makes a tombstone for a DID that somebody brought ("PLC operations").
- **signPlcOperation signs what the reference would**, also an operation without our rotation key: with a code from their mail, an owner may leave us. Members that the lexicon calls unknown are looked at first (`Edits::read`).
- **submitPlcOperation refuses** what would take our rotation key, the account's signing key or KEM key, this server or the handle out of the document. Whoever wants that sends the operation to the directory without us. An operation that
  names another account's DID can't exist, since an operation has no DID in it: it goes to the session's DID, whose last operation it has to follow and whose keys have to have signed it, and that is the directory's to check.
  **Another signing key or KEM key is welcome if its secret waits here for this account** ("Another key for an account").
- **A DID that lives elsewhere by now isn't renamed here.** Whoever has moved away may have left our rotation key in the DID, and has an account here that is turned off, and perhaps sessions that somebody has stolen. So updateHandle looks where the last operation
  says that the account lives, and refuses if that isn't this server, under its present name or one from before.
- **What an account asks for itself** (updateHandle, submitPlcOperation, and the operator's two methods of com.atproto.admin that change a DID) goes out with `If-Match` too, but also to a directory that may not look at it. What is at stake there: the last operation that we were told of is a few
  milliseconds old. If somebody has changed the DID in that time, or the directory told us of an older one, with a key that stands behind ours in the list, ours would undo theirs, though the account itself has just asked for it. With submitPlcOperation the operation is the owner's own, and names the one before itself. With a directory that heeds the header none of this can happen.
- **Nothing is signed that leaves nobody**: `rotationKeys` has to have one to ten different keys that are keys. With an empty list nobody could ever change the DID again.
- **The code** (purpose `plc`) is as in "Codes in mails": once, 15 minutes, ten wrong guesses. It is used up in the batch that the signature goes out with, so of many requests that have it one gets a signature, and one that fails at the
  directory leaves it good. The directory is asked only after the code was right. The batch expects the account's row too, so a session that ends in that moment gets none.
- **One change of an account's identity at a time**: the hold `plc/<did>`, from before the last operation is read until the answer. After every hold the rows are read again.

**First the directory, then our rows.** The other order would have the server say a handle that the document denies, and there is nothing to take back in the directory. So:

| What happens | Then |
|---|---|
| the directory refuses (4xx), or can't be reached | nothing has changed here. The client gets its words, or a 500 |
| it answers with 5xx, or not in time | it is asked for the last operation once more. If that is ours, by its CID, all goes on; else the client gets the first failure |
| our row changed in between, for whatever reason | Conflict, and the job runs again. The answers that it has already are facts, so nothing is sent twice. If the handle is somebody else's by then: "Handle already taken", while the directory names it. Only an admin's method or a restart can bring that about, as the handle is held |
| all sessions of the account end in between, by a new password, a takedown or its end | whoever asked is refused, and the change stops there: the directory has the new handle and we the old one. The document that we knew is forgotten (`Job::once`), so describeRepo says at once that the handle isn't right. Some minutes later `finish` finds the note, sees that the account's `epoch` is another one, takes nothing over, and has others look again by an #identity. updateHandle with the handle that the account has here sends an operation that puts it back |
| the same with submitPlcOperation | the document has changed, nothing here has, and whoever asked is refused. The #identity comes with `finish` |
| the process dies before the operation is out | nothing has changed anywhere |
| it dies after that, before our batch is durable | the directory has the new handle and we the old one. **What was sent is noted** (`k/i/`), on disk before it goes out. The next process asks the directory at its start, and brings our rows up to it, with the event (`identities::finish`). So does this one some minutes later if it was the store that had no room |
| this, with submitPlcOperation | the same: the event goes out, and the account has the key that the operation gave it |
| it dies before the operation is out, but after the note | the directory's last operation is another one, so the note goes and nothing else happens |
| the next request about the same DID comes before `finish` | it does that itself, first of all (`identities::settle_first`). So there is never more than one operation of a DID that nobody knows about, and if the directory refuses the next one, no key and no handle of the one before is lost with it |

updateHandle for any other DID (did:web) asks for its document afresh, and that has to have the handle already.

`tools/surface/move.py` kills the process at those places, and at moments all over an import.

### Another address, and other keys

identities.rt has what the operator can have changed at one account's DID, and rounds.rt goes through all accounts with it. The requests are in docs/SURFACE.md, "The operator's own requests", and what an operator does with them in docs/PUBLIC.md, section 11.

**When the server gets another name** the DIDs of all accounts name one where nobody answers any more, or somebody else does. `DIAMONDBACK_HOSTNAMES_BEFORE` says which names were ours. With those

- `renew` gives each did:plc whose last operation says that the account lives at such a name one operation with the present address in its place, and nothing else: but if the handle is below that name, and the document has it, the same below the present one comes into its
  place too. `Config::renamed` has the rule. The other rows go with it in one batch: `a/`, `h/`, #identity, #account, #sync. A relay takes a server under another name for another server, so it hears all that it would of an account that has moved;
- a session's token from before goes on, whose `aud` is the server's old DID (`Config::is_our_did`). Apps that sign in by OAuth know the server by its address, and have to be let in anew;
- whoever asks for `/.well-known/atproto-did` below such a name still hears whose handle it is, as long as the name leads here and the account has it.

**When the server gets another rotation key** `DIAMONDBACK_ROTATION_KEYS_BEFORE` has the ones from before. Whatever is to be signed, an operation of a DID that names one of those is signed with it (`Config::signer_for`), so nothing stops working. `renew` puts the present one into its place, at the same place in the list: whoever's key
stood before ours still has more say than we do. Somebody who has the old key can't undo that: in the directory only a key that stands *before* the one that signed can.

**Another key for an account** (keys.rt, `find_waiting` and `switch`). The secret has to be here first: from reserveSigningKey with the DID, or drawn by `rekey`. Then the document has to name the key, and only then our rows do. That is one place in the code, whoever begins it:

| | How the document gets it | What has our rows follow |
|---|---|---|
| the owner of a did:plc | reserveSigningKey, signPlcOperation with it in `verificationMethods`, submitPlcOperation | submitPlcOperation. If they send it to the directory themselves, with a rotation key of their own: activateAccount, which looks at the document |
| the owner of a did:web | reserveSigningKey, and their document | activateAccount |
| the operator, for one account | com.atproto.admin.updateAccountSigningKey, with a key from reserveSigningKey | the same request |
| the operator, for all | `rekey`: a new signing key and a new KEM key for each | the round |

- **No secret can be lost.** Before the operation goes out both keys are in `k/next`, on disk. A key that was only reserved could go for want of room ("Keys that are reserved").
- **A commit with the new key** is in the same batch, with the same records and a later rev, since nobody can check the old one with the document any more. #sync says so (after #identity), and the next #commit follows on it. The reference's `rotate-keys` does the same.
- **Between the directory's answer and our batch** a write of the account still gets the old key, and whoever checks it with the document at that moment throws it away. The #sync that comes right after has them fetch what they lack. Each batch with a commit expects `k/sign` as it was read, so none is signed with the old key after the switch.
- Tokens for other servers have the new key at once. Those that the account got for this very server before end with the old key.
- An import that is written in parts goes on: `switch` tells its row of the new commit, or somebody could activate half of a repository.

**What can't happen, and why:**

| | |
|---|---|
| It changes a DID that has moved away | `plan` looks at the last operation's own `atproto_pds` before anything else. What isn't our address, now or by the setting, ends it there, for all tasks |
| It changes one whose owner is just taking it away | if the signing key in it isn't ours and doesn't wait here, it is only listed. `publish`, which puts ours back, is for the operator who has looked |
| It follows on something else than what it has seen | the operation names the CID over all of the last one, and the directory gets that in `If-Match` too. If somebody was faster, it looks again from the start |
| It says something new that nobody wanted | `plc::Change` has the only four things that can be new. The rest is copied, and an operation with a member that we don't know isn't followed at all |
| It is a mistake with the names that sends thousands | without `send` it only says what it would do, for each account. `alsoRanAs` in the answer has names that the server had and nobody has set |
| A copy of the data is started under another name, and takes everybody away from the server that goes on | `identities::who_answers` asks at the old address. If a server there still calls itself by the old name nothing is sent, unless the operator says `anyway`. That can't see one that is off for the moment, so PUBLIC.md says it too |
| The directory answers with an older last operation, as a copy of it would that is behind. **Then an operation of ours could undo what came after**: the directory takes one that forks the log if its key stands before the key of what it undoes, and an owner's own key may stand behind ours | `If-Match` has the operation that we know, and the directory refuses ours if it has a later one. This rests on the directory: one that doesn't look at that header would take it. So nothing goes out for the operator unless the directory's answer has an `ETag` with the CID of the last operation (`Last::is_named_by`), which the directory's own server has since it looks at `If-Match`. `tools/surface/dids.py` tries both with the real one's code |
| A copy of the data puts keys into the directory that the real server doesn't have | a round with keys stands still in any other process than the one that began it, until the operator says `go-on`. `renew` goes on by itself, as it would do the same in every copy, and only under the name that it was for |

**A round** does one account after the other, by the very handler of the single request, as a job without a client (`rounds::run`). So it has the same holds, notes and conflicts as anybody's request. How far it is is in `k/a`, written after each account. An account that was changed has its row `k/r/` in the
batch of the change, so a round that goes on after a crash passes it by.
While the directory doesn't answer, says 429 or 5xx, or the egress proxy lets no more writes out (20 in an hour in `deploy/`), no other account would fare better: all of it waits, for a minute, then two, up to an hour. The directory's own limit, ten operations in an hour for one DID, is that account's alone, and it is tried again an hour later. So is one that
another request is at, a minute later. After ten tries it stays in the list as it is.

**did:web.** Nobody here can change such a document. The round says what has to be in it, and once it is right, takes a handle or a key over and tells others.

**An account whose DID somebody has changed elsewhere** isn't noticed by itself: nothing asks the directory without a reason. The owner sees it in checkAccountStatus, and the operator in a round without `send`, which finds all of them. Nothing is turned off for it: an account that has moved away without a word is of no use to
anybody here, but relays take no events for it from us either, and the DID may come back.

**An account that is deleted leaves its DID as it is**, as in the reference. Its end would be for good, and somebody who comes back, here or elsewhere, needs it. Only its owner's own rotation key can still change it then, or ours in the operator's hands. A DID ends by us only if no account ever came of it ("PLC operations").

### Keys that are reserved

reserveSigningKey and reserveKemKey (keys.rt) need no session, as the account comes later, and each leaves a secret on the disk. So each client may have 60 of each an hour, and the server keeps 10,000, some 2 MB: the next one takes the place of
the oldest. That is kinder than a refusal. With 84 addresses a stranger can push out all others' keys in an hour, and whoever has an IPv6 /48 has 65,536 that count as such. Then a new account gets other keys than its owner reserved, and
activateAccount says so if the document names the old ones. getRecommendedDidCredentials has the right ones, so that costs an operation and no account.

A key that was reserved for a DID goes to the account that createAccount makes for that DID, and the batch that makes the account removes it: so no two accounts have one, also if two requests come at once. createAccount for a DID wants a token that the
DID's own key signed, so a stranger who reserves a key for somebody's DID gives them a key that nobody knows, and gets nothing. One that is reserved for the DID of an account that is here waits for it ("Another key for an account"). **A key that was reserved without a DID goes to nobody**, also if the document names it. A document proves nothing about a public key: anybody can write somebody else's into theirs, and would have the secret behind it sign for them.

## A createRecord, from bytes to answer

| Step | Where | May wait for |
|---|---|---|
| Head in; route, method, `Content-Length` against 1,000,000 | loop | the client |
| Body in | loop | the client |
| Token: HMAC, claims, scope | loop | |
| `json::parse`, `json::check`, `check_input` | loop. All of this is on a disk thread from here on if the body has over 16 KB | the disk's lane then |
| Rate limit (3 points for the token's DID, and more for a record over 20 KB) | loop | |
| View of owner 0 if `repo` is a handle; View of the account: `a/`, `k/sign`, head | loop | disk, if cold |
| Record: `$type`, lexicon and key on the JSON, then to CBOR | loop | |
| Blobs that it names: their `f/` rows. Older likes, follows..: `l/` | loop | disk, if cold |
| `repo::apply`: tree, commit, signature, event's CAR | loop | disk, if tree nodes are cold |
| `weigh`: more points if all but the record takes over 50 KB | loop | |
| `submit`: `expect` nothing, `prev` is the head that was read | loop | |
| Durable: the group's `fdatasync` | sync thread | **the disk, always** |
| Answer | loop | the client |

So a warm write waits in one place, for a sync that it shares with everything else that came in meanwhile. A cold one waits for reads too, on a disk thread, and starts again from the View. The answer's
bytes are made before the submit: they depend on the commit, not on the sync.

A View is one state, so head, tree nodes and rows fit together; if another write to the account comes first, `prev` no longer holds and the run starts again. createRecord then draws the same record key (rule 3), and the new
rev is later than the one it lost to: a rev is the clock's, but at least one more than the head's.

## The firehose

A batch's events get their positions in the batch's order, inside `submit`, and batches are ordered by `submit`. So the order that consumers see is the order in which the store changed, for all accounts, and it can't be got wrong later.

| Batch | Events, in this order |
|---|---|
| New account | #identity, #account (active), #commit, #sync |
| New account with a brought DID | none, until it is activated |
| Activation | #account (active), #identity, #sync |
| Write | #commit |
| New handle | #identity |
| Deactivation, takedown and its end | #account with the status |
| Deletion | #account (deleted), in the batch that deletes: the store hides the account's earlier events |
| Import | #sync |

A consumer (hose.rt) is a `Source` with a cursor and no buffer: `events_after(cursor, room, Cached)`. Frames are the bytes in the log, shared by all consumers. If it says Cold, one piece is read on the disk lane and the consumer
is woken; if it is at the end, `on_events` wakes it. A slow consumer costs a cursor. It is dropped with `ConsumerTooSlow` when a read says that there is a `gap`: something behind its cursor was forgotten before it was read. How many
events it is behind doesn't matter. http ends one too whose socket is stuck, for 5 minutes or while memory is short: what waited is thrown away, and `too_slow` has the same last message for it.
An event that can't be read ends the stream with `InternalServerError`, as long as the store still tries to read it, which is some minutes. Whoever comes back at once finds the same. Once the store has given it up (`Gap::Lost`), a consumer
hears `#info` OutdatedCursor "Some events can't be read any more. Possibly missing events" where they were, gets what is behind them, and goes on. If the stream ended there too, everybody would come back to that place until it's forgotten, and have nothing of what all accounts wrote for a day. A consumer that knows only the name takes it for what it is,
missing events. **What was lost isn't sent again.** A lost #commit shows at the account's next one, which doesn't fit. Nobody hears of a lost #account or #identity: the store's line in the log names the accounts, and to write new events for them would be the next step.
`held` tells http what was read from the disk for this consumer alone, and an export (sync.rt) what it has ready or is reading, and what the store keeps for it. On the first read after a client's own cursor, a gap is `#info` OutdatedCursor instead. With no cursor it starts after `last_event()`; beyond that, FutureCursor. That is, unless it's in front of `log_start()`: then the host lost its data and began anew, and such a consumer first hears `#info` OutdatedCursor too, and gets all events from the first one on. That goes for a store without an event as well. Before `first_event_since(now - 1 day)`, first `#info` OutdatedCursor and then from there.
The store keeps events for an hour longer than that (`Config::keep_events_ms`, which main.rt gives it). If both were 24 hours, whoever had been away for longer would begin with the very event that is forgotten next. If that happens before its next read, the stream ends with
ConsumerTooSlow, and it has to come back and has the same luck again: 13 of 276 replays in a build with a minute for both, and none of 280 in one that forgets after 70 seconds. Now it has an hour for what it begins with. One that needs longer is still told so.

### After a restore

A server that was restored from a backup has lost what came after it, a second or a week, and others have it ([backup/DESIGN.md](../backup/DESIGN.md), "Numbers, and what the network has seen"). `diamondback restore` writes the row `s/j/`, and one `s/a/` for each account. Then restored.rt has a thread that goes through these. It sleeps between two
documents and waits for the disk like `orphans`:

1. **It asks for the document of each account's DID**, ten a second. If that names another server or another signing key, or if the DID has ended, the account is deactivated here, a row `s/f/` says why, and nobody hears of it. If nobody can say, it is asked again after ten minutes, and nobody hears of it before.
2. **It tells others of those that are here**: `#account`, and for an active one a new commit of the same tree with its `#sync`. The new `rev` is later than any that the lost server gave out, and without that consumers would take the `#sync` for old. An account that has written since the restore needs none of it.

`Pace` holds that to `BACKUP_ANNOUNCE` events a day, a sixteenth of them at once. The batch that tells of an account removes its row, so each is told of once, whenever the process ends. Mind that a deactivated account may be on again with `activateAccount`, which looks at the document itself.

`mark` runs in the program of the restore, when no server has the store. It also ends sessions, if that is wanted: the `epoch` becomes the time, and a thousand more than before at the least, since the lost server may have given out tokens with one or two more. It goes by `next_epoch` too, so that two ways back to one copy don't begin alike. Codes from mails go then too, as one that was used since is there again. `renumber` always wants it, and leaves the app passwords.

**No epoch comes round again.** An access token, a service token for here and a ticket of the two lists (YubiKeys, apps) are known by the account and its `epoch` alone. Say an account has 3 in a copy, and the server that goes on without that copy gives it 4. If somebody goes back to the copy, a token with 4 is refused, until something ends the account's sessions here: with 4 as the next one it would be good again, and with it the thief's session that was the reason for all this. So the next one is the time. If the epoch is later than that already, as a clock was ahead, it grows by as much as the time says, so that two servers that go on from one copy still have different ones
(`rows::next_epoch`), and a new account in data that were restored once begins with the time too, as its number may have been another one's. That holds however the data came back, also by a copy that somebody made by hand, by `deploy/quick back --lose-it`, or with sessions that go on. An older program adds one, so for it `renumber` changes the rows of all accounts, before any server has them. What its own `renumber` leaves is for `yubikeys::mend`. If that is cut off, the file `RESTORED` says what is still to do, and no server starts before it is done.

Everything else that may come back has a random name, and its row is here or it isn't: sessions with their refresh tokens, grants and the codes for them, app passwords, codes from mails, invite codes. These are as they were in the copy. The last use of a YubiKey goes back as well, and then only Yubico knows that a code was used, which it does.

**What is from before.** All that is there when `mark` runs is from before the restore, and all else is from after it. A time in a row doesn't say which, as the old server's clock may have been ahead by days when it wrote it, and right again at the end. So where it matters something else says it:

| | What says that it is from before |
|---|---|
| a DID without an account, `g/` | `mark` writes it into the row (`orphans::mark_restored`). **Nobody may be told how to end one of these**, as the account may have been made right after the point. `DIAMONDBACK_END_DIDS` doesn't end them either: the setting may be left from the old server's days. If its owner comes back with it the row goes, with the next sweep |
| whether an account has written since, and so needs no word to others | the rev that it had then, in the key `s/a/` |
| an account that lacks something | the row `s/u/`, which goes when it is deleted or on again |
| what was to be said once more, `w/` | `mark` takes all of it |
| sessions, app passwords and grants, if they are to end | the `epoch`, or their rows are gone |
| a rev | nothing asks. Each new one is above the one before it, above the later of the two clocks by the old server's last word, and above what a server that was restored itself had to give (`begins_at`). As long as the clock hasn't come there a start goes on behind all that this server has given, by the length of its log. One that is ahead of all of them leaves out a second for each restore that there was |
| a cursor of the firehose | the range in `s/j/`, which nobody else gives out |
| an operation that was on its way for a DID, `k/i/`, and a round, `k/a` | the directory is asked what the DID has now, and the process in the row isn't this one |

And these go by a time all the same, as with any server whose clock was wrong ("Which clock"), and nothing worse comes of it:

| | |
|---|---|
| sessions and grants, if they stay | what ended after the point is good again until its own time is over, and the restore says so |
| codes from mails, `m/` | 15 minutes. One that was used after the point is good once more in that time, for whoever has the mailbox |
| an address that changed without a code | the 72 hours count from the change. If that came after the point there was none, and the old address is back |
| an upload that no record names, `b/` | it goes six hours after it came, or later in doubt. If its record is lost, so is what it was for |
| a warning, `y/`, and what a space's host or a syncer is to hear, `z/t/` and `z/y/` | it is sent once more, and says the same |
| invite codes, `i/`, reserved keys, `d/` | they have no time that counts. A code that was used after the point can be used again |

### Asking relays to come

A relay reads the firehose of whom it knows, and it knows whom somebody has asked it to crawl. crawlers.rt does that for the relays in `Config::crawlers`. As in the reference, an event has them asked once it is durable, and at most once in 20 minutes. **More than
the reference does, they are asked several times whenever one may have lost us**: about 1, 5, 10, 20 and 40 minutes after each start, and after somebody has left who had the firehose open for 20 minutes or more. Up to half of each time is added by chance, and no event is needed. A
thread of its own waits for that, and only if there are relays. `on_events` leaves word on the sync thread, which is all that anybody who writes ever waits for. The answers come to an event loop, up to 30 s later, and a failure is a line in the log. Such a request takes no place from anybody and is
no part of `Runs`, so the end of the process doesn't wait for it.

**Why one request isn't enough.** This is what Bluesky's relay does (`cmd/relay` in indigo, September 2026):

| What happens | What it does |
|---|---|
| its connection to us ends | it tries nine times within some seconds, and then each 30 s. After 15 tries, 3 to 3 1/4 minutes in all, it takes us for gone, and never tries again by itself (`relay/slurper.go`) |
| requestCrawl | it looks at our describeServer for 5 s at most, and answers 400 if it can't reach us (`handlers.go`) |
| and it can, while it reads or still tries | 200, and nothing else (`relay/crawl.go`). **So a request in those minutes is lost** if none of the tries that are left gets through |
| and it can, after that | 200, and it connects at once |
| how often | there is no limit for a host that it knows. Of new ones it takes 50 a day |

So while it is still trying it is back within 35 s of our return. Whoever isn't there after a minute has given up, or is about to, and the second request comes after its last try. The others are for a relay that is away for longer itself.

**Nobody is taken for a relay.** Who opens the firehose doesn't say who it is, and anybody may. So we don't look whether a relay is there, and ask one that is there too. That costs it one look at describeServer.

- **If one may have been lost while such a row of requests runs, that row goes on as it would have**, and another one begins with its last request. However often that happens meanwhile, it is one. So a relay that is lost late in a row, when nobody writes, may wait 40 minutes for the next request.
- A start begins its row if there is an event in the log, and a new server with its first one.
- The first event after a start has all of them asked at once, even if the last time was less than 20 minutes ago, as every start did before. A minute has to be over. And if 6 requests went out within the hour, which takes several starts, it waits for the limit below, but never past the 20 minutes. The program before this rule asked at the first event after every start, however many there were, and this is the case in which we are later than it was.
- Any other event within the 20 minutes is no reason, not even later, as in the reference.

**The most that a relay can get** is 8 requests in any hour (`MOST`), so 192 in a day, and never two within a minute (`APART`), whatever happens here, unless the clock is set back and the server starts again: times that lie in the future are dropped then. The times are in the row `l/`, so a server that starts again and again gets no more. Only 6 of the 8 are for the requests that need no event, and for the
first event after a start. An event that comes 20 minutes after the last request has two of its own, and there can't be more of those within the hour. So it never waits.

**What strangers can do.** Whoever holds the firehose open for 20 minutes and leaves, again and again, has a new row begin whenever one ends. As long as nobody writes that is at most 6 in an hour and 144 in a day for each relay, and with events at most the 8 and 192. They can't have a request left out or put off, as nothing here goes by who
is connected.

What isn't noticed: a relay that is connected and doesn't read, until http drops it, after 30 s if something waits for it, and after 90 s without a word. And one that leaves before its 20 minutes are over, after the last row has ended: the next event has it asked.

- The row is written before the requests go out, but nobody waits until it is on disk. A machine that loses its power just then may ask once more than it should.
- After a restore the row is that of the backup, and that is a start like any other.
- Times in the row that haven't come yet are dropped at the start: the clock was wrong then, or is wrong now. So for the hour after that the limit may not count all requests.
- The requests go through the egress proxy like all others, so a relay's name that leads to a private address is refused there.

## Blobs

uploadBlob gathers up to the limit in memory (a limit for all uploads together is http's `memory`), hashes and sniffs it, and on the disk lane writes `blobs/<account>/<cid>` under another name, syncs it, renames it and syncs the folder. Then
it submits the `f/` row, marked temporary. A record that names it makes it permanent in its own commit. When the last `x/` row of a blob goes, the `f/` row goes with it, and the file after that batch is durable. So a
row always has its file, whatever the moment of a crash. A file without a row can stay behind, and the next start sweeps those (`Files::sweep`): the folders of deleted accounts before the listener opens, single files afterwards on a
thread of their own, as each takes a read of a row, some 0.1 ms if that is only on disk. It goes by the rows of the start and leaves alone every blob that was uploaded since. Later, large uploads should go to the file as they come.

The same blob can be uploaded again while its last record is deleted. So an upload pins its file (files.rt) from before the file is written until the row is submitted, and the removal, which looks at the row
once more, leaves a pinned file alone. While a file is being removed an upload of the same one can begin, but it waits on the disk lane before it writes. The lock itself is held for the maps only, as event loops take it too.

**A takedown outlives the record.** If a blob is taken down when its file goes, with the last record that names it or after 6 hours without one, its row stays and says `gone` (`Blob::without_file`). So nobody uploads it again by deleting the post first
(SURFACE.md, "Where we differ from both", also says why the file isn't kept). This is the only row without a file. It counts for nothing: not in `b/`, not when the bytes are added up, and not for the sweeps, which remove a
file that has only such a row. Only checkAccountStatus counts it as here if a record names it: it is expected then, and nobody can bring it. The end of the takedown deletes the row, and so does the end of the account. Until then it is there for whoever names
the blob: an upload and a record are refused, and an import that brings a record with it leaves it as it is, also when that record goes again. An import that deletes many records counts these rows with what the moderators wrote (`weigh_delete`), so that it
splits before it is too large.

**It may also come before the blob.** A takedown of a blob that the account doesn't have makes the same row. Else a moderator whose order comes a moment after the owner's deletion would read `"applied": true`, nothing would be kept, and the next upload would
bring the picture back: with a deletion sent at the same time that was so in 78 of 150 rounds. These rows have no limit. Each takes a request by the operator or the moderation service, and is some 150 bytes. Whoever can send those could take down every account
here, and an account's own owner can't make one. A takedown of a CID that no upload can have, as a record's, still leaves nothing.

**An upload that no record names** (staged.rt) is there for 6 hours, as the lexicon says. Each password has at most 1,000 of them and 20 times the largest size, and all that an account has now have twice as much together. So a hundred accounts that only upload
hold 20 GB, and not the disk. A password is the account's own, an app password, or what an app was allowed (its grant). An upload counts for the one that its token came from, and so does one with a service token that somebody got with a session
here, as Bluesky's app does for videos. If two passwords upload the same blob it counts for the last one. But if one of them is the account's own it stays with that, so nobody who revokes an app password loses what came with their own (`staged::keeper`).

**They end with their password.** Whoever has a stolen session or an app password can use up its 1,000 in a second. If that lasted for 6 hours the owner couldn't post a picture until then, with a new password or without that app password. So from the batch on that
ends a password its uploads count for nobody. For that this batch needs to say nothing about them: `by` has the account's epoch, which that batch raises, and for a program also the key of the row that it deletes (`q/<mark>`, or a grant's). Whoever counts looks if
that is still so (`has_ended`). An app's access can also end by its time, and its row stays then, so for a grant that is looked at too (`grants::has_run_out`). A takedown of the account and its end raise the epoch too, and end all sessions, so uploads go with them as well. The rows, their notes and their files go right after that, by the thread that cleans up after the request
(`Done::ended`, `staged::clear`), a hundred with each batch, and cost nobody points. Where no request ends it, or the process ends before that, the sweeper finds them: it looks at all that wait at its start and every 5 minutes (`clear_all`). If the store takes nothing at that moment, or others of the same account come first 30 times (6 of 80 revokes beside 24 uploads at once on a slowed machine), they stay until its next round, but only on the disk. A round is cheap: with 100,000 waiting uploads in 50 accounts it took 0.7 s of that thread's time right after a kill, with cold reads.

**What an account brings along** (`pay::BRINGING`). Somebody who moves here has thousands of files, and nobody wants to wait for a day with every thousand of them while the account is off. So while the account isn't active a file that one of its records names costs neither one of the day's uploads nor a point for
writing, but one of 25,000 an hour and 50,000 a day that are there for nothing else. Which file it is nobody knows before it is here. So such a request counts there first (`pay::asker`), and `blob::upload` counts it once more, as everybody's, if no record names the file. It doesn't have to be missing: whoever sends all of them again after
a try that was cut off gets on too, and that takes no room. The repository has to be here first, as before that no record names anything. How much that can be is bounded by what the records name, by `DIAMONDBACK_ACCOUNT_BLOBS` and by `DIAMONDBACK_KEEP_FREE`; without the second one account can take 260 GB a day.

**A revoked app password gives back the room, but not the requests.** The points for writing, uploadBlob's 1,000 a day and importRepo's 20 an hour are the account's, whichever of its programs has used them up ("What an account writes"). So an owner who throws out
an app that has used up the day may still get a 429 `RateLimitExceeded` for up to 24 hours, for a picture as for a post. They can't begin anew with a revocation: whoever holds the owner's session could make and revoke app passwords for ever, and have a whole day
with each. **The way out at once is a new password.** It begins all of them anew, and there is as much as before for the owner, as all that the account has had together may be twice as much.

An import in parts, by an older program, may have taken a blob's last record away that a later part would have brought again. Such a blob waits too, but it was here before, so it has no `by`, takes none of the room, and doesn't end with a password. The same goes for what waited when this server didn't write down yet for whom.

The owner may upload all the while that they go. Each upload changes `b/`, as each of these batches does, so a batch that takes long would never get its turn: with 16 uploads at once, 8 of 25 revokes gave up and left files for up to 6 hours. So `clear` looks once for what has
to go, and the more often others come first the fewer go at a time. With that, 125 of 125 left nothing. The other way round, uploads at once keep each other waiting, and 8 tries were too few for 18 of 22,500 on a busy machine. They have 40 now, and none of 90,000 was a 503.

What it costs, with the real program and store on a busy machine: an upload takes 0.25 ms at the median, and 0.35 to 0.5 ms if 99 app passwords have something waiting, since it looks for the row of each. A revoke answers after 1 to 3 ms, whether something is left waiting
or not. 900 files are gone 60 ms after that, and 0.45 s if the account has 21,000 others, as it has to look at all of these. A revoke that ends nothing reads only the row `b/`.

The row `b/` of the account counts them. Every batch that adds a blob, names one for the first time or deletes one expects that row, so uploads at the same time can't pass a limit together. A run looks at it before it asks for the file to be written, and an
upload that then isn't taken after all, for that reason or another, removes its file. The driver's sweeper goes through the notes `b/<created>/..` every 5 minutes and at the start. A note only says when to look: the blob's row says whether it is still
temporary, and from when. An account that is deleted takes its notes along. An import may bring a record between the look of an upload at what names its blob and its batch. Then the blob counts as waiting although a record names it, until the
sweeper looks or the record goes. The other way round the only record that names it may go in that moment, and at a blob without a row it leaves no sign. So the batch of the upload expects the `x/` row that it found, or the blob would be there for good and nobody would name it.

**What an account may have in the store** is one number, `DIAMONDBACK_ACCOUNT_DATA`: the bytes of its files, and of what the log says and they don't have yet (`View::size`). It is asked before whatever a client can write any amount of: records, also those of spaces, settings, and imports, which come to the
same limit by their own way (below). An account that is full gets a 400, `AccountDataFull` (`Found::has_room`), and still can sign in, delete, and import something smaller. What it deletes counts until the housekeeper has written its files anew, within a week. Points say how fast
somebody can write, and this says how much there can be in the end. Without it an account could have 5 GB more each week.

- **If the operator says nothing it is a twenty-fifth of the disk** that has the data, 500 MB at the least and 10 GB at the most (`files::usual_account_data`), and the log says at the start how much that is. A disk of 40 GB gives 1.6 GB, which is some 2.8 million records. An import may take four times as much for a moment, a sixth of the disk. So it takes
  25 accounts to fill it with records, or seven whose imports are all at their largest at the same moment. What uploads take is another matter: that has only the limit of `DIAMONDBACK_ACCOUNT_BLOBS`, which nobody has set who hasn't said so. `deploy/` takes a twenty-fifth of `DATA_LIMIT` instead, as its folder isn't a disk of its own.
- **An account that has more already**, since it was here before the limit or since the operator has set a lower one, keeps all of it, and is full: nothing of it goes, everybody can read it, and it can do whatever a full account can. The first time in a day that it is refused something the server's log says who it is, how much it has and how much it may have.
  The operator can set a higher number, which counts from the next start on. There is none for a single account.

**A blob that is too long for memory** goes into a file as it comes (`Filed` in arrival.rt), and that file becomes the blob's. A post may have a video of 300 MB, so whoever moves here may bring some, if the operator lets them (`DIAMONDBACK_BLOB_LIMIT`). Before this each was in memory as a whole. A video of 300 MB took 260 MB and was
a 503 in the end, as http has room for 512 MB on each event loop, and from 64 MB on it was one as soon as its sender had anything else under way. Now it takes 12 MB, coming and going (`tools/surface/large_blobs.py`).

- **Up to 8 MiB nothing is different** (`input::LARGE`): the body is there as a whole when the handler runs. With the usual limit of 5 MB there is no other blob. A body in chunks, which doesn't say how long it is, is gathered up to there, and goes on into a file if it is longer (`Admit::Either`).
- **What is asked before the first byte is read:** who sends it, whether its length is within `DIAMONDBACK_BLOB_LIMIT` and within what is left of `DIAMONDBACK_ACCOUNT_BLOBS`, and whether there is a place for it and room on the disk beside `DIAMONDBACK_KEEP_FREE` and all that others are writing just now (`Promise`). Without a length the two limits end it as it grows, and
  the disk is asked for the next 32 MiB each time.
- **The hash, the length and the type are worked out as it comes.** The first megabyte mostly says what a file is (`sniff_start`). For those where it takes more, such as a song with a large picture before it, up to 34 MiB of the file are read again, by one upload at a time. A test compares what beginnings of every length say with what the whole file says.
- **Nothing is copied.** The file is in `blobs/passing` under a random name until it is whole and on the disk. Then it is renamed to its CID, and the row is written after that, as with every blob. So a kill leaves the blob or nothing: the next start empties `blobs/passing`, and removes a file that has its name but no row. 32 kills at any moment and right after the
  last byte left nothing else.
- **Eight may come at once**, two for an account and four from one client. They have places and threads of their own, so slow videos keep out neither imports nor pictures, and imports keep out no video. Whoever finds none takes the place of the slowest that brings less than 256 KiB in a second, by the same rules as at imports, and a new password ends within two seconds what comes with the old one.
  *What can still be done:* whoever has some accounts here can hold all eight for as long as their uploads of the day last, of which each that begins to come costs one. Then nobody else brings a blob of more than 8 MiB. They can fill the line of those who wait too, and then everybody else is refused at once.
- **Who waits for a place** (`Arrivals::join`). Whoever sends six videos at once has places for two, and the others' turn may come in a second. So they wait for up to 25 s, and nobody reads their bodies: each costs its connection, the 256 KiB that http has read ahead, and as much in Linux. 64 of them took some 20 MB. No thread waits and nobody
  looks from time to time. Under the lock that counts the places there is also the line of those who wait, each with what is to be called once. Whatever makes room calls the first of them who may have it, by the order in which they came: the end of another upload, or a piece of any other one that finds that one of the eight has got too slow. So as long as
  somebody waits nobody who comes later passes by, and nobody waits who may have a place. A test does that at random and looks after each step.
  - *Why 25 s:* Cloudflare ends a request if its upload isn't read for 30 s. After that time it is the 503 that it would have been at once, and costs none of the day's uploads. So waiting helps where the line is fast enough: of six files of 20 MB at once two got in with 10 Mbit/s, as without waiting, four with 20, and all with 30.
  - *How many:* 8 for an account, 16 from one client and 64 in all. The next one gets its 503 at once. So does one in chunks, which doesn't say how long it is: 8 MiB of it are in memory by then, and it would keep them.
  - *What happens meanwhile:* its token stays good, as for one that is coming in. When a password of the account ends, the account's own or an app's, or the account, all that wait for it look at the account again at once (`Called::Look`): whoever may stay goes back to where they stood. Whoever goes with a reset, or before more has come than http
    reads ahead, makes room at once. **But a client that just closes isn't noticed** before its turn: what it had sent stands in its kernel, and the end behind that. Then its place is free again after a moment. Until then it counts among the eight that its account may have waiting. When the server is told to end, all of them hear that at once.
  - *Imports don't wait so.* The second of an account has to be refused while the first is under way ("A repository that no batch has room for"), and whoever moves here sends one. The files of an account are many.
- **One that this server fetches** (pull.rt) is asked for as one of up to 8 MiB at first. If the answer is that it is longer, it is asked for once more, and goes the same way into a file. There are two places for these, and a job without one waits, before it has asked.
- **A packed one** (`Content-Encoding`) may have 8 MiB, as it comes and once it is unpacked, and else it is a 413: nobody unpacks a file here, and what is unpacked is in memory as a whole. http counts what has come, and that says nothing of what becomes of it. Until 2026-12-22 the bound for that was `DIAMONDBACK_BLOB_LIMIT`. With 300 MB there, 48 uploads of
  284 KB each took 2.4 GB, and now it is 90 MB (`tools/surface/packed.py`). **No setting raises the bound of anything else that is unpacked or gathered here:** repositories and those of spaces 32 MiB, their other state 12 MB, JSON 1 MB, answers of an AppView that we read 4 MB. A blob that this server fetches isn't unpacked at all, as it has to be what its CID says, and what goes to
  or comes from a file is never in memory as a whole.

**What all blobs of an account take** has a limit if an operator sets one: `DIAMONDBACK_ACCOUNT_BLOBS`, in bytes. The setting and the error's name are ours. Without the setting there is no limit, and only that of requests holds an account back, which is 1,000 uploads or 5 GB a day (`BLOB_LIMIT` is 5 MiB), and for one that moves here what its records name, 50,000 or 260 GB a day. An upload that doesn't
fit gets a 400, `AccountBlobsFull`, whose message says how much there may be and what to do. Bluesky's app shows an upload's message as it is, and it tries a 5xx again, which would be of no use here.

- `all` in the row `b/` is the sum of `size` over the account's `f/` rows, waiting ones and those that records name alike. That is what the files take: a blob has one row, however many records name it and however often it is uploaded.
  An upload adds to it, and it goes down with the row: when the last record goes that named the blob, or after 6 hours without one. A moderator's takedown changes nothing in it as long as the file stays, and then it goes down as for any other.
- It changes only in the batch that adds or deletes the row, and that batch expects both rows. So a crash can't come between them, and nothing has to be counted at a start or at an upload. What a record
  says about a blob's size doesn't count, and neither does a blob that an imported record names and that never came.
- Where an older program has written `b/`, or counted nothing yet, the first batch that needs the row adds up those of all blobs, on the disk lane if they are more than a page, and writes it. It is counted without the setting too, so that a limit can be set at any time. An account that
  has more by then keeps it, and can't upload until it has less.

**What an account writes** isn't in it. The limits of writing (`DIAMONDBACK_RATE_LIMITS`) are what bounds that: 5,000 points an hour and 35,000 a day for each account, where a create costs 3, an update 2 and a delete 1. A new password has as many again, once (below). If that were all,
one account could take 5 GB in an hour and 35 GB in a day with records, and more with preferences. So **who writes much pays more**. One rule for all of
them: what is ordinary costs what it costs at the reference, and each 20 KB (20,000 bytes) that a request writes beyond that costs one point more.

| | Points | which cover |
|---|---|---|
| createRecord, putRecord | 3, 2 | the first 20 KB of the record, and 50 KB of all else that it writes: the tree's nodes, the commit, the rows |
| deleteRecord | 1 | 50 KB of all that it writes |
| applyWrites | the same for each write | the first 20 KB of each record by itself, and 50 KB of all else for each write, added up. One without any write makes a commit too, and costs 1 |
| putPreferences | 2 | the first 20 KB |
| importRepo into an active account | 1, and at most 20 an hour | the first 20 KB, and 200 KB of a file that is larger than 32 MiB or comes slowly, or of what goes into the account's files and not through the log. And 20 points for each stride of the look (below) |
| importRepo while the account isn't active | the same, from points of its own (below) | the same |
| every other method, if it writes anything | 1 | the first 20 KB |

No post, like or profile comes near 20 KB. Who writes long documents pays 7 points instead of 3 for one of 100 KB. A repository of 30 MB comes in for 1,500, so an hour has three of them beside the posts. One of a million records, 353 MB, goes straight into the account's files, and costs some 4,000.

**Every batch costs its account points, whatever method made it**, since a method without a limit could fill the disk by itself: an account that was turned off again and again took 14 to 19 GB an hour. `pay::submit` (pay.rt) is the only place where a batch goes
to the store, and a test looks for others. A method that somebody adds costs points without an entry anywhere. What differs from that has its name in a list there, with the reason:

- *Who pays* is whoever is signed in, also for what is written elsewhere. If nobody is, it is whom the handler names (`turn.payer`), as at a sign-in, or else each account that the batch is about. Keys that somebody reserves for an account to come belong to
  nobody, so all strangers have 5,000 points an hour and 120,000 a day for them together. Anybody can have any number of addresses, so a limit for each is no bound. But whoever has many can use this one up, and then nobody can reserve keys until the
  hour is over. So only these two methods may leave it to the strangers (`FOR_STRANGERS`). Any other whose batch is nobody's, and that names nobody, answers with a 500: a mistake of ours, which would otherwise let one stranger keep all others from it.
- *What the server does by itself* (what `sweep` in staged.rt and warnings.rt writes, and a DID's row before the PLC directory hears of it) costs nobody anything, and neither do the operator's and the moderators' methods.
- *Methods with points of their own* (`APART`), each with others than the rest. Whoever has used up the points for writing still has to be able to sign in, to stay so, and to throw a thief out:

  | | an hour | a day | whose they are, and the busiest honest client |
  |---|---|---|---|
  | createSession, `/oauth/authorize` | 200 | 2,000 | the password's: the account's own, or one of an app. A program that runs every minute and signs in each time takes 60 and 1,440. One address can't have more than 300 a day for one name in any case |
  | `/oauth/token` | 100 | 1,600 | the app's, which needs one an hour. An account can have 200 apps, and what all have together, 300 and 4,800, is enough if each of them runs all day. The first tokens of an app are the password's that let it in, or the apps from before could keep a new one out |
  | `/oauth/revoke`, and every other end of an app's tokens | 400 | 400 | the account's. Never reached: it has 200 apps at most, and lets in 100 in a day. If this refused one, whoever has stolen a token could go on with it |
  | refreshSession | 200 | 2,000 | the session's, from its first token on, or the app password's for all of its sessions. The same program takes 60 and 1,440 if it renews each time. Bluesky's app needs one in two hours, and one more for each start |
  | deleteSession | 400 | 4,000 | the same. No more end than come by the two above |
  | revokeAppPassword | 300 | 300 | the account's. Never reached: it has 100 at most, and makes 100 in a day |
  | createAppPassword | 100 | 100 | the account's. The method's own limit lets no more through |
  | resetPassword | 5 | 10 | the account's. Each takes a code from a mail |
  | importRepo, while the account isn't active | 100,000 | 200,000 | the password's ("A repository that no batch has room for"): a point an hour for each 100 KB that an account may have (`DIAMONDBACK_ACCOUNT_DATA`), and 5,000 at the least. Whoever moves here with a million records takes some 4,000, and with 14 million, or 5 GB, some 50,000 |
  | each of the eleven for mails, codes, the address, the handle, the account's end, and turning it on | 100 | 1,000 | the account's: an owner who tries a few times. A mail has a limit of its own, of 5 an hour, or one in two minutes for a new password, and a new handle has 50 a day |

  All sessions together have three times as much as one, and so have all app passwords, and all apps that have tokens, since there can be any number of the first and a hundred or two of the others (`TOGETHER`).
- *Each password has as much room on the disk as the reference gives, and all that the account has had together twice as much* (`Payer::of_user`): the points for writing and those for moving in, uploadBlob's 1,000 a day and importRepo's 20 an hour. So a thief may use up the day of the
  password that was stolen, and the owner, back with a new one, deletes at once what the thief has posted, puts a picture into a post, or imports their own repository. And whoever sets ten new passwords in a day gets no more than twice as much by that. The limits of mails, handles
  and app passwords have no such second end: they leave little behind, and a new password takes a code from the account's mailbox.

**Nothing that somebody does without the owner's present password may use up what the owner needs to get the account back.** So all points in this table but those of resetPassword belong to the password: the account's `epoch` is in the name of the window
(`Payer`), and a new password begins all of them anew. Sessions and access tokens from before are refused before anything counts. And before there is a new password, one stolen session or one app password can't keep the owner from
signing in, nor the owner's other sessions from going on. (It can have all but one of the places that the account has at the disk, for bodies over 16 KB and uploads, and then the owner's at another address get in one at a time beside it, and a 503 for more.) All else belongs to the whole account until then: the points for writing, and a stolen session can use up the mails and codes too. An app password gets at one thing that the owner needs, the new handles: 10 in 5 minutes
and 50 a day. tests/src/rescue.rs
has every method that isn't a GET tried by a stranger, a stolen session, an old password, an app password and an app, as often as it takes, and then the owner has to get in with the password, with a new one by mail, and undo the rest. A method that somebody adds ends that test until
it says what a thief would do with it. What stays:

- Three stolen sessions together, or three rogue app passwords or apps, can use up what all of their kind have in an hour. The owner still signs in, and a new password ends it.
- With 10 new passwords in a day somebody could have all of these eleven times. That is what the 10 are for: it is part of the most that one account can write, below. Whoever has the owner's mailbox can use them up too, but then the account is theirs.
- A thief with a session of an account that isn't active can replace its repository. A new password ends an import that isn't at its end at once, and nothing of it stays, but it doesn't take back one that is: the owner sends a file, with points that nobody else has used,
  or activates the account as it is.
- A thief who gets the second password of a day too has used up the writing of that day.

**What changes nothing isn't written, and costs nothing** (`Found::write`): an account that is off is turned off again, the address is the one that it has, a token is used a second time, a blob is here already. Nobody hears of it either. It goes by what the handler has read, and
not by what is there once the batch comes: of two requests with one code, the second would then find the code's row gone, as its own batch leaves it, and pass for the first.

**What fails because of us costs nothing**: after any 5xx the points are there again, and so is the import or the upload among those that the account may send. There are five exceptions. Tries at something that isn't ours stay counted (a password, a mail, another handle). So does the file of an import that came so slowly that another got its place, and what an import has looked at ("A repository that no batch has room for"). So do requests that lost to
others of the same account 8 times, as each run may have made a large tree. Of these an import costs what its file costs, and what it would have written goes back (`Limits::give_unwritten`): it would be up to a third of an hour's points each time,
and a program that writes once a second is enough to keep a long one from its end. And nothing goes back once a batch is written.

A point is taken before a request does what it can't take back, such as a mail, an operation for the PLC directory or a blob's file (`pay::charge_ahead`). Otherwise others would hear of something that the store then isn't told.

The points for records are counted three times (limits.rt):

- **By what came, before anything is looked at** (`came`): a record by its block, as the disk keeps that and not the body (numbers such as `9e9` have 4 characters in the body and 9 bytes in the block, so a body of 1 MB can make a block of 2), a repository
  by its file's length, preferences by theirs. So a request that is refused, or changes nothing, costs that too, and for whoever has no points left nobody reads a file or makes a tree.
- **Before a body is parsed** (`count_none`): for whoever has no points left it isn't parsed at all, so the answer is 429 then even if the body is broken. A body that is refused as it is parsed or doesn't fit its lexicon costs a point for each 20 KB beyond the first 20
  (`count_refused`), so one of 1 MB 49. It is up to 100 ms of work, and when it was free one account could cause that ten times a second for each of its addresses. Now it is some 100 times an hour. An honest client pays what the same record would have cost, less 3 points, and nothing at all for what
  is ordinary. Methods that cost points only if they write are free here too: they take 4,096 values, which are under 2 ms. What stays cheap is a body with the same names again and again: it's a small record in the end, so 1 MB for 3 points, 50 ms each, 1,666 times an hour.
- **By what it would write, before the store gets it** (`Price::of`): `weigh` (weight.rt) adds up what the batch puts into the log. Only what is more than the first count is charged. If others come first and the handler runs again, only what is more than the last
  time. Some writes are refused after their tree was made (`Stop::Late`), and cost what it would have taken: those that name a blob which isn't here, and those whose event would have more than 2 MB, which cost as much as the largest that is taken.

What is over the limit isn't written and takes along what was left, as at the reference. So nobody has a second large tree made for nothing in the same hour. But what the hour refuses doesn't count for the day (`take_all`), or a client that
goes on asking for a few seconds would have no points left until the next day.

**Why there is a second count.** An account picks its own keys, and the hash of a key says in which layer of the tree it is. Whoever picks 2,300 long keys that are all in the lowest layer, which three of four are, has one node of nearly 2 MB, and each
write makes that node anew: 5 GB in an hour, with records of 10 bytes. Nobody can tell from the request. Preferences are written again with what an app password can't see, and a small file can remove a large repository.

**Why 50 KB.** No ordinary write may cost more than at the reference, and a delete that costs more than 1 may only come up in a tree that was made for it. How many bytes one writes beside its record, the largest of 10,000 creates, 10,000 updates and 10,000 deletes
(`tools/surface/tests/src/trees.rs`):

| Names of the records | in a tree of 10,000 | of 100,000 | of 1,000,000 |
|---|---|---|---|
| TIDs in five collections, as Bluesky's app does it | 9,380, 10,158, 9,926 | 7,263, 12,742, 12,510 | 10,687, 14,588, 13,810 |
| TIDs in one collection | 3,164, 7,909, 7,585 | 4,505, 10,626, 10,884 | 2,996, 14,038, 13,330 |
| 13 random letters | 8,971, 9,024, 8,793 | 10,592, 10,447, 10,387 | 14,800, 13,680, 15,169 |
| 64 random letters, as long as a digest in hex | 12,627, 13,159, 13,098 | 16,814, 16,761, 17,218 | 18,811, 18,557, 18,596 |
| 200 random letters | 20,922, 21,328, 22,535 | 31,295, 31,089, 30,760 | 35,926, 37,981, 37,653 |

And the largest of a million of each in the tree of 1,000,000: 10,919, 15,118 and 14,887 with TIDs in five collections, 19,714, 20,476 and 20,083 with 64 letters, 38,878, 40,025 and 40,128 with 200. So 20 KB would have been too few with 64 letters, and 40 KB with 200.
Half of all writes take 3 to 10 KB, or 11 to 19 with 200 letters. The rows aren't in these numbers. They are some hundred bytes for a post or a like. A name can have 512 letters, and then a million records with random ones would cross the line now and then, for a point more. We know of
nobody who names records like that. An applyWrites of 200 takes 11 KB for each write at most.

Measured with `tools/rig/fill.py` on crates/store, with everything that the limits allow to one password of an account. With a second one in the same hour or day it's twice as much of each:

| One password writes | in an hour | in a day | which stay |
|---|---|---|---|
| updates of one record with the longest text, 1 MB | 98 MB | 689 MB | 25 hours, as events for the firehose |
| updates of one record made to be large, 2 MB | 97 MB | 686 MB | 25 hours |
| new records like that | 97 MB | 682 MB | until they are deleted |
| updates of one record just below 20 KB | 64 MB | 436 MB | 25 hours |
| 11,666 posts with 300 letters, one by one (seven runs) | 10 to 19 MB | 63 to 83 MB | 25 hours, and 13 MB of it until they are deleted |
| updates of a tiny record in a tree of one node of 2 MB, which was made for it (5.0 and 26.8 GB before the second count) | 102 MB | 572 MB | 25 hours |
| preferences of 299 KB (10.8 and 258 GB before they cost points) | 95 MB | 663 MB | 25 hours |
| imports of 30 MB that each bring new records (0.6 and 14 GB before) | 90 MB | 687 MB | until they are deleted |
| updates of a record just below 20 KB in a tree of one node just below 50 KB | 175 MB | 1,219 MB | 25 hours |
| **the most that a point can give, 50 KB:** deletes one by one, of tiny records that came with one import, in a tree with a root of that size | 254 MB | 1,745 MB | 25 hours |
| files of up to 270 MB into an account that isn't active, which each bring new records of 2 MB (`moves`) | 559 MB | 1,117 MB | until they are deleted |
| the same, but each file replaces the last one (`replaces`) | 558 MB | 1,116 MB | 25 hours, and 279 MB of it until they are deleted |
| in each hour `moves` while the account is off, and new records of 2 MB once it is on again (`turns`) | 656 MB | 1,806 MB | until they are deleted |
| every method that has points of its own, with the owner's password and three app passwords, until they have none, and 200 small requests of each of the others (`methods`) | 19 MB | | 25 hours, but for some rows |

No request of any method in the last row wrote more than 6.7 KB. **The most that one account can write while it is active** is the bold row twice, and the last one again
with each new password and in each hour. All of that in one run over a day, with ten new passwords (`most`, 197,635 requests that were answered with a 200): 555 MB in the first hour, which had five of them, 3.5 GB at the most at any time, and 113 MB a day later. All of these were measured while the log kept 24 hours. The hour more comes to what one hour may write:
with a new password twice a day for three days the bold row takes 3.99 GB at any time and not 3.57 (`--days 3 --renew deletes`), as the first hour of a day is there beside the same one of the day before. For imports that each replace the last file it is 3.13 GB over two days and not 2.57 (`--days 2 --renew replaces`). Requests for keys, which take no account, have 20 MB an hour for all strangers together (`keys`). The script knows the methods from route.rt, and stops if there is one that it has no request for.

**Does anybody who behaves come to a limit?** `tools/rig/busy.py` does a day of each of these with the real program and the real store, its clock going ahead from one request to the next, and then does it more often until there is a 429:

| Who | Could do it | and then this says no | which is |
|---|---|---|---|
| Bluesky's app for 16 hours: 60 starts, 200 likes, 50 follows, 60 posts, half of them with a picture, 60 changes of the preferences | 32 times as often | 35,000 points a day for records | the reference's |
| 25 videos by a video service, each with a picture and a post | 20 times | 1,000 uploads a day | the reference's |
| a tool that likes and unlikes something every 30 seconds | 3.0 times | 35,000 points a day | the reference's |
| four pictures every ten minutes | 1.7 times | 1,000 uploads a day | the reference's |
| a post each minute, by who renews the session each time | 1.3 times | 2,000 refreshSession a day for a session | **ours alone** |
| a post each minute, by who signs in each time, always from another address | 1.4 times | 2,000 createSession a day for a password | **ours alone** |
| the same from one address | **no: 300 a day, one every five minutes** | 300 createSession a day for an address and a name | the reference's |
| ten programs with an app password each, which sign in and post every ten minutes from one address | **no: 300 a day of 1,440** | the same | the reference's |
| somebody deletes 10,000 old posts one by one | in 2 hours, with two waits | 5,000 points an hour | the reference's |
| somebody puts 3,000 accounts into a list | in an hour, with one wait | 5,000 points an hour | the reference's |
| somebody moves here with 28 MB of records and 3,000 pictures | 16 times | 50,000 files a day that its records name | **ours alone**. By the reference's 1,000 uploads a day it takes 48 hours, with three waits |

So nobody who behaves hears a no from us that the reference wouldn't say, but for `DIAMONDBACK_ACCOUNT_BLOBS`, where it is set, and `DIAMONDBACK_ACCOUNT_DATA`, which nobody comes near who doesn't mean to. With 2 GB an account is full after 2,000 pictures of 1 MB, which is one a day for five and a half years, and **whoever has more than that
elsewhere can't bring all of it here.** The two uses that don't fit are those of programs that sign in anew for each post. The reference refuses them too, so whoever writes such a program has met that already; a session that is renewed is what they need. A sign-in that
gets a 503 since all places for hashing are taken counts for the 300 too.

**An account that isn't active has the points for moving in besides**: with the usual setting 200,000 a day for each password and 400,000 for all. "What the largest import can cost" says what that comes to.

Under all of it is `DIAMONDBACK_KEEP_FREE`: an upload that would leave less than this on the disk gets a 503, and so does an import whose file would, or all that it would write. That goes for one that makes the repository smaller too, as the store writes first and
makes room later. The store needs room there too. It takes no writes when there is none, and after a crash it doesn't even open.

## An account that moves here

A client makes the account with createAccount and `did`, which starts deactivated, then sends the repository (importRepo), the blobs that listMissingBlobs names, and the preferences, then changes the DID's document, and activates the
account. `tools/surface/move.py` does all of that between two servers of ours.

**importRepo** (import.rt) replaces the repository by the one in a CAR file. The file is a stranger's: whoever has an account chooses each byte.

- **What is checked**: each block against its CID (car); the tree's shape, the order of its keys and that no node is there twice (`mst::Walk::strict`); that each record that is new is a DAG-CBOR map and has the size that a client may write;
  that the commit is of this account's DID. Missing blocks may be ones that the repository has already, as in the reference. **What isn't**: the commit's signature, as in the reference. The file comes with the account's own session, which could write
  the same records one by one, and the key that signed it may be out of use.
- **What comes out**: a commit of our own over the same tree, signed with the account's key here. Its `rev` comes after the old server's, so that whoever knows the repository from there takes the new one, but not if that is more than 5 minutes ahead of
  our clock: one file could else keep the account from ever writing with a sane `rev`. Rows for blobs and links are written as if a client had made the records. Blobs may be missing.
- **How large.** What comes with a file of up to 32 MiB and weighs less than 32,000,000 bytes with all its rows goes in at once, as one batch: the store takes none from 32 MiB on. That is counted on the way, so no file makes us build one that is
  much larger. In numbers: 60,000 likes (20.4 MB), 42,000 replies (27.4 MB) and 80,000 follows (19.0 MB) fit, and 65,000, 45,000 and 85,000 don't. A larger repository goes straight into the account's files, and nobody but the operator's disk sees a difference ("A repository that no batch has room for"). Records have
  2,000,000 bytes at most, and keys 830. A file may be as long as an account may be large, and have 23 million blocks, for which there is memory. What is over a limit gets a 413 that names it.
- **One at a time for each account and password** (the hold `import/<did>/<epoch>`, by the epoch of the session that asks and not by what the account has a moment later): the second is a 503. Of two at once one would undo what the other did. One of an older password can write nothing more, so it isn't waited for.
- **What it costs others.** Without a session of ours the body isn't read (`auth::may_have_session` looks at the head, before the body). The event loop looks at the account and the CAR's head only; the rest is in the lane `import`, one at a time.
  While the store takes the batch in nobody gets a View. The memory is the file, a map of its blocks, and a copy of what changes. Eight more may wait with their files in memory, 256 MiB together. A body that doesn't come at once goes to a file on the disk
  (below). An account may send 20 files an hour with one password, and 40 with all that it had. Each costs points by its length.
- **Who hears of it**: nobody, as long as the account isn't active; activateAccount sends its events later. For an active account #sync, which tells relays to fetch the repository again.
- **What stays behind** if the process is killed: the old repository or the new one, whatever their size. A client finds out which from checkAccountStatus: `indexedRecords`, and `repoCommit` has changed. It can send the file again in any case, and the end is the same, but for a new commit. If only the client
  leaves, the import goes on.

**A repository that no batch has room for** (large.rt), as more comes than 32 MB, or as more goes. An older program brought it in parts of 8 MB, each a batch with a whole and signed repository, one behind the other. That took six times the file's length in writes, and half a gigabyte of memory; a kill
left the account with a part of the way; and an account in use could have none, as each part was a #sync for all who follow it. Now the store writes what comes straight into the account's next files (`Store::load`, store/DESIGN.md, "A repository that comes as a whole"), and one small batch at the end makes them the
account's: with its #sync if the account is active, its rows, and all that an import changes beside the repository. **So nobody ever sees a part of it, and whatever ends it on the way, the account has what it had.**

- **The body goes to the disk** as it comes (arrival.rt), into a file without a name, so nothing of it is left when the request ends or the process dies. A length over the limit is refused before the first byte is read, and so is one for which the disk has no room: the file, and two and a half times as much
  for what comes of it, beside `DIAMONDBACK_KEEP_FREE`. The answer says how much is missing. Without a length that is looked at again for every 32 MiB. Two and a half is right for life-like records, which take twice their file while they are written, and is a guess for others.
- **Eight such files may be there at once** (`Arrivals`), from the first byte to the end of their import, two of them from one client, and one for each account. A sender can take hours, so a place can be lost. One that somebody sends with an older password ends within two seconds after the
  new one, with a 400 `ExpiredToken`, and doesn't count if the owner comes before that. One that comes from an app ends as soon after the app's access, with a 401 as at any method, but it counts until then, so the owner's own may get a 503 for two seconds. And if all eight are taken and another one comes, then the slowest of those that bring less than 256 KiB in a second loses its place to it, with a 503 that says so. That goes by the last minute, and not before
  the first 30 seconds are over. As long as nobody waits, anybody may be as slow as http lets them (16 KiB in a second). Why 256: on a line that sends 2 Mbit/s the most that comes through Cloudflare's tunnel, 100 MB or 300,000 records, takes six and a half minutes, and a million records 21. Whoever has less
  can be put out again and again while others wait. Whoever gives a place up before the end, or loses it, is judged after 5 s instead of 30 for an hour, by the address and by the account.
  Or eight accounts that begin anew every 27 s and send nothing would have all places. So without sending an account holds one for 125 s in an hour at the most, as it has 20 imports, and all eight for an hour take some 230 accounts. **What can still be done:** somebody who sends
  17 Mbit/s all the time, with eight accounts and four addresses, holds all eight. Then nobody else brings a file over 32 MiB, or slowly, for as long as that goes on: the largest file takes five and a half hours at that pace, and costs its account 25,000 points, of which a day has 200,000. An operator who sees that takes the accounts down, which ends their files within two seconds.
  Small files that come fast aren't concerned: they wait in memory for the lane.
- **The file is looked at once, from its beginning to its end**, and each block is hashed. In memory stays where each of them is: 12 bytes, and up to 14 while they are gathered (`Index`). Then the tree is walked through, which gives its nodes in the order in which an export has them, and they go into the new file.
  Then the records in the order of their keys, 4,096 at a time, which are read in the order in which they stand in the file. Then the store writes its tables, and the account's rows between those that come with the records.
  So a file that is broken at its end may have made us write nearly all of it, and nothing of that is ever anybody's. It has cost its points.
- **The room on the disk is looked for beforehand, and kept** (`files::Promise`). An account of 10 GB can need 40 GB for a moment, and there may be several imports at once, so each says how much it is still going to write: at first the rest of its file and two and a half times all of it, then what its `Weight` says, and less and less while it writes. Whoever comes with another import hears
  a 503 before their file is read if there isn't room for both. Uploads and all else don't count what is promised, only what is really taken, or somebody who sends a large file slowly could keep all pictures out. So if others fill the disk meanwhile, an import finds that out within the next 32 MB that it writes, ends with the same 503, and all that it
  has written goes at once. What `DIAMONDBACK_KEEP_FREE` keeps for the store is never touched by any of them.
- **What all of it will take is known before the first record is written** (`Weight`). A small file can say much: a record of 40 KB may name a thousand blobs, and for each there is a row with the record's whole key, up to 900 bytes. A file of 700 MB with nothing but such references makes an account of 9.8 GB, and 28 GB are on the
  disk while its rows are sorted. So the first look counts the blobs that each block names, and the walk through the tree the bytes that each key shares with the one before it. From that `Weight` says what the account's files will have and what stands aside meanwhile, by how the store writes its pages. For all shapes that `tools/import` makes that was right to 3 of 100.
  It decides whether the account may have as much, whether the disk has room for it, and whether there are the points. A file that is made to mislead it can have a third more, and ends where it comes to that.
- **A file may leave out what is here.** Nodes and records that it lacks are taken from the account's repository, as the reference does. The answer is a 400 if they aren't there either.
- **The look costs what it does** and not what the file's length says, and others have their turn in between. Without that, a file of 1.8 MB with 10,000 keys that all name one record of 1 MB was hashed 10,000 times: 50 s in which nobody else's import went on, for the price of 1.8 MB. And one of half a
  megabyte with 590 keys and a record of 480,000 tiny values took 27 s to read again and again. Now
  - each block is hashed once, when its place is noted. Whatever is read of the file later goes by that place, and is compared with the CID that stands before it;
  - all of it goes in strides of 40 MB. Each byte that is read, hashed or written counts as one, each key as 1,000 beside its record and a quarter of that when the tree is walked through for the first time, each value in a record as 25, and each block as 200, which is about how the times compare. Before each stride its 20 points are paid, and
    nothing gives them back. After each the import goes behind the others that wait for the thread;
  - it ends as soon as what the account's files would take is more than the account has points for. So a small file whose keys name large records many times costs what a large one does.

  A million life-like records take some 60 strides of a tenth of a second.
- **What changes meanwhile stays.** Only the repository has to be the one from the beginning: after another commit the import begins anew with the same file, which it needn't hash again, and after the fourth time it is a 503. All other rows of the account may change while it goes on: a session, an upload, a takedown. If it is one of those that
  the import has to do with, those of blobs and their uses, of links and of records that are taken down, the account's rows are gone through again, and the repository stays as it is written. The others are none of its business. Uploads that wait for a record that comes lose their password and their time, as with any record that names them. The
  files of blobs that no record names any more go right after the batch.
- **Who may stop it.** The token may run out on the way: one that was good when the request came is good to its end. A takedown, a new password, and an account that is deleted or activated all change the account's row, and the batch expects that as it was. So an import that somebody began with an older password writes nothing any more, and it is over within two seconds.
  An app that is put out ends its import too. When an import loses to somebody it goes to the end of the lane's queue. Whoever activates the account in the middle has the old repository, and then the new one, with a #sync.
- **An import that an older program has left in parts** may have a row `c/`, which says that the account has a half. As long as that is there, with the repository's commit in it and the account's `epoch`, activateAccount answers with a 400 that says to send the file again (`Coming::is_under_way`). Any import ends it. **A new password ends it too**: the owner has the choice at once, to
  import a file or to activate what is there, and a thief who began one and cut it off can't lock them out.
- **An account that is active** pays with the points that it has for writing, 5,000 an hour. So its file may have 400 MB, which cost some 4,500, and else it is a 413 that says to deactivate the account first. Whoever follows it hears of it once.
- **It waits for nobody.** Next to nothing of it goes through the log, so it needn't wait until the store has written what others gave it. An import that is one batch does: what waits there is in memory, and from 384 MB on the store refuses everybody's writes. So it doesn't begin while there are more than 192 MB (`Config::tail_bytes`, which says why not less)
  (`Stop::Behind`): it looks again after 20 ms, behind those who wait for the same thread, and becomes a 503 after ten minutes of that.
- **What an import has in memory.** Whatever its file holds, an import never has more than 200 MB beside 24 bytes for each block of the file, and for each record that the account has and the file leaves out. All that are larger than a batch have 400 MB together (`large::INDEXES`): each books 70 MB, 14 bytes for each block, and 10 more for one that names blobs,
  so 88 MB for a million records, and all of it for the 23 million blocks that there may be at the most. It books by the file's length before that is read, and again when it is known. Whoever finds none waits as above. So the sum is bounded, and not the number. One that is a batch books nothing, but there is only one of these at a time: up to 160 MB for a file of some MB with 110,000 keys.
  *How this is known:* `tools/import search` makes files by chance, with records of any size under any number of keys, copies of blocks, long keys, blobs, blocks that are left out, and gaps, much of it at the edges of `RECORDS`, `BYTES`, `AT_ONCE` and `GAP`. It sends each to a server that has just started, measures what that has in memory, and compares the export. It is a search and no proof.
  *What makes it so:* what a batch of records reads goes by the places in the file, each of which is read once, however many keys name it (`take_records`). A block that stands in the file many times has four places in the index at the most. A mark in the index comes from a secret of the import, so nobody can make two blocks alike. What the store sorts is in memory 16 MB at a time, however much it is.
  And the beginnings of its pages, which are in memory whenever its files are open, may take half of `DIAMONDBACK_FILES_MEMORY`: a repository whose keys are long, and differ only at their ends, gets a 413. The same goes for whoever writes into such an account (`Found::has_room`).
- **Points** (`Payer::of_import`). While the account isn't active its imports have points of their own, as many as all that an account may have takes, with its file. **Each password has these for itself, and all that the account has had together twice as many**, as everywhere: an owner whose thief has emptied the repository can bring it back right after the new password. Turning the account off and on doesn't bring new ones: an active
  account pays for its imports with what it writes with. A byte of the account's files costs a tenth of what one in the log costs, as that one is written twice or more often and stays for 25 hours, and this one takes the place of what was there. The file that comes costs as much, if that is more than what it writes.
- `move.py` has an account whose repository takes many strides, and kills the process at moments all over its import. Each time getRepo gives the old repository or the new one, whole and signed, and the file that is sent again ends with an export that has the file's blocks, byte for byte. The same after a SIGTERM, and if the client leaves. And once somebody sets a new password in the middle.

**What the largest import can cost.** On a large disk, where an account may have 10 GB, somebody with one account that isn't active can cost the operator this at the most, and with less all of it goes down in proportion:

| | one password in an hour | in a day | the account in a day, with new passwords |
|---|---|---|---|
| files that come, 10 GB each (50,000 points before they are looked at) | 20 GB | 40 GB | 80 GB |
| written into the account's files, and besides, while rows are sorted, up to twice as much again | 20 GB | 40 GB | 80 GB |
| processor time of the one thread, if all points go into strides | 500 s | 1,000 s | 2,000 s |
| what stays until it is deleted | 10 GB, and never more, however often and in whatever way it writes | the same | the same |
| on the disk at the same time | the file, the old repository, the new one, and what is sorted: 40 GB | the same | the same |
| memory | the 400 MB that all large imports have together, and up to 160 MB for the one that is a batch | | |

2 GB, as on a disk of 50 GB and with `deploy/`, are enough for three million records, which few accounts have. `DIAMONDBACK_KEEP_FREE` holds whatever the setting is.

Measured with `tools/import`: Rattle's program with its checks, the real store, on a machine that others used, with a load of 60 to 130, while one client read and one wrote all the time. The processor time is the whole server's and says more than the clock here:

| What comes | File | It took | Processor time | Memory of the process | Written | Longest read or write of others |
|---|---|---|---|---|---|---|
| 1,000,000 life-like records, 353 bytes each with their share of the tree | 353 MB | 23 s | 8 s | 123 MB | 1.1 GB | 89 ms |
| 3,000,000 | 1,059 MB | 47 s | 26 s | 173 MB | 3.5 GB | 238 ms |
| 6,000,000 | 2,117 MB | 50 to 109 s | 48 to 59 s | 233 MB | 6.9 GB | 190 ms |
| 14,000,000 | 4,936 MB | 369 s | 152 s | 406 MB | 16.2 GB | 442 ms |
| 450 records of 1 to 2 MB | 670 MB | 5 s | 4 s | 74 MB | 1.3 GB | 93 ms |
| 1,000,000 of the smallest records | 87 MB | 3 s | 2 s | 75 MB | 0.4 GB | 11 ms |
| 7,300 records that name 9,490,000 blobs, and say nothing else | 698 MB | 130 s | 50 s | 141 MB | 27.6 GB | 564 ms |
| the first file again | 353 MB | 4 s | 2 s | 127 MB | 0.4 GB | 15 ms |

Of the 14 million records 7.6 GB stay, and 9.8 GB of those that name so many blobs, which is all that an account may have. With 5 GB of these the answer is a 413 after 56 s, most of which is the upload: "it would take 33509 MB with all that belongs to it".

The program from before took 22 s of processor time for the first of these on the same day, 465 MB of memory, and 2.3 GB of writes. Each export had all blocks of the file, byte for byte, and no other but the commit.

And for those that are one batch, by an earlier version, with a load of 80 to 100. Two clients read and one wrote at the same time:

| What comes | What was there | File | It took | Longest read or write of others |
|---|---|---|---|---|
| 60,000 likes | nothing | 20.4 MB | 1.2 s | 150 ms |
| 42,000 replies | nothing | 27.4 MB | 0.4 s | 72 ms |
| 140,000 of the smallest records | nothing | 12.1 MB | 0.8 s | 183 ms |
| 35 records of 900 kB | nothing | 31.5 MB | 0.3 s | 42 ms |

**How long a client waits.** An import that is one batch takes one or two seconds, and one of a million records seven with a processor for itself. A tunnel or a proxy in front of us may give up on an answer before a larger one is through (Cloudflare after 100 s). The import goes on then, a second one is a 503 until it is through, and
checkAccountStatus shows the old repository until it shows the new one. With a file that comes in pieces (below) whoever didn't hear the answer asks for it again, and an account that is fetched has nobody waiting.

**checkAccountStatus** walks through the whole tree, and **listMissingBlobs** through the rows `x/`, from a page to the next. An account that lacks nothing has all of its rows read each time. Both begin on the event loop and go to a lane of their own after
2,000 steps, so nobody's upload waits for them. There they let others go first after each stride of 20,000 (`Stop::Paused`), with the place in the lane that they have, and what they know is in `Facts` until the next one. All of it goes by the view of the first, so the answer says how the account was at one
moment. An account can only ask each of them once at a time there, else 503. So whoever sends many has them refused as soon as one of its own is under way, and doesn't keep others waiting behind them. Beside 18 requests at a time for three accounts with 200,000 records an upload took 2.5 ms, and 25 ms at the most (1.9 and 66 ms without them).

The walk goes along the account's files, as an export does (`View::nodes`): their nodes stand there in its order. Looking for each by its digest took 9 s of processor time for a million of the smallest records, and now it is 0.2 s; for the six million records of 2 GB it was 20 s, and now it is 1.5 s. Counting each block once takes 6 bytes for each, and at most 15 MB: with more than that some of them say how many of all came twice (`Distinct`).

**What the tests notice.** 41 mistakes were planted into what importRepo, checkAccountStatus, listMissingBlobs and the reserved keys do (import.rt, moving.rt, keys.rt, and four in write.rt, links.rt and signup.rt), and
tools/surface/tests/src/moving.rs ran against each. 36 were noticed at once and four more by tests that were written for them. The last changes nothing that anybody could see: without its `expect` for the key's own row, `reserve` still can't give two keys to one DID, since
every batch that writes such a row where there is none writes the count too, and expects it. In directory.rt and plc.rt it was 34 mistakes: 31 were noticed at once and one more after a test was corrected. The other two change nothing
either, since a second check catches the same. All of this ran with stand-ins for the store and http.
Of 86 more in large repositories (large.rt, and what import.rt, pay.rt, job.rt, files.rt, account.rt and moving.rt do for them, spaces too) the tests notice 82, eleven of these by tests that were written since. Two of the others only have another check say the same a little later: without the first question whether the disk has room, and without the look at the codec in a record's CID. The last two are in what `Weight` says of keys and of links.
That has nothing real beside it in the tests. It was compared by hand, for each shape that `tools/import` makes: 536 MB where it came to 530, 53 and 53, 1,320 and 1,311, 179 and 178, 230 and 227.

**Who leaves goes without a word.** goat and the scripts turn the account on at the new server and off here right after that. Events of two servers reach whoever listens in no order, and nobody hears of the account's state again until it changes. So our "deactivated" must not come behind the
new server's "active". Nobody needs it: what a server says of an account counts for nothing once the DID names another. `status::has_moved` asks for the DID's document first, and if that names another server the batch has no event. That question must not be what stops somebody from turning
their account off: it takes 3 s at the most, and a job whose question finds no place goes on without the answer (`Facts::can_miss`). `tools/moves/run.py --only "at once"` moves accounts one after the other, with a directory that is some way off, and looks who is off afterwards.

**Who comes is announced twice.** The old server may be one that does send its "deactivated" at that moment. So whatever activateAccount has turned on has a row `w/<account>` in the same batch, and a minute later `again::sweep` sends #account, #identity and #sync once more, if the account is still active
then, and takes the row away. By then the DID has named this server for long enough that nobody takes the old one's word. It also helps a new server whose first account moves in: a relay that has just been asked to come has no cursor of ours and begins with what happens from then on, so it
misses the events for which it was asked. Whoever has the repository sees by the rev that it's the same.

### A file that comes in pieces

A tunnel or a proxy in front of us may let only so much through at once (Cloudflare's 100 MB are some 300,000 records), and a line that breaks at the end of 5 GB would have to carry them again. So importRepo also takes its file in several requests (pieces.rt), by the IETF's draft for that. docs/SURFACE.md has the requests.

**An upload is a file and a row.** `blobs/<account>/upload-<id>` has what came, and `i/u` whose it is and until when. How much has come says the file alone, so no row can disagree with it, and a piece costs one batch whatever its length. Each piece is on the disk before anybody hears of it, also the part of one that broke off: `HEAD` never says more than a crash
would leave, and never less than it said before. An account has one upload at a time, as it has one import, and a new one ends the one before, whose file goes before a byte of the new one is written: there may be no room for both. A file that comes at once ends an upload too (`give_up`). A start removes files that no row names. A new upload has its file before its row, so the file is pinned until then, as a
blob's is (`Files::pin_upload`).

**It waits for six hours after something has come, also after a piece that broke off, and for three days in all.** A piece that brings nothing doesn't make that longer. `sweep` removes what is over, by `c/u/<ends>`, which is in that order, and leaves alone what somebody is at: a piece may take longer than six hours. Before the import begins, which may have to wait for others, the row gets its time anew if less than half of it is left.

**The last piece is an importRepo.** Its job finds the file complete, and runs the same handler with it that a body in one request gets. So there is one set of checks, prices and limits. The batch that makes the repository the account's also writes into `i/u` that it is done, so whoever asks again hears that, and a crash can't come between the two. An import that is refused because of its file ends the upload
as well, and its answer is kept. What another try may change (429 and 5xx) leaves everything as it was.

**One request at a time has the file** (`Turns`). The draft wants the next one to end the one before: whoever sends it has given that one up, but we may still wait for its bytes. The one before looks at that with each piece of its body, and four times a second when nothing comes, and lets go. Whoever came last gets the file. While it is imported nobody does.

**What a stranger with an account can do with it.** It costs what the same file costs at once, by the bytes that came, and a point for each request at the least. **These are paid before the bytes are written** (`Meter`): all of `Content-Length`, or if there is none, 200 KB at a time. What was written stays, so its points don't go back whatever becomes of the request, and the last piece doesn't pay for it again. Its body has one of the eight places for these and can lose it if it comes slowly.
Between two pieces it has none. That is no sign of somebody who holds places and sends nothing, unless the piece was slower than the floor and took five seconds or more (`Arriving::is_done`).

What is new is that a file stays without an import. So it has two bounds that a file which comes at once doesn't have:

- **It counts in what the account may have**, beside its records and settings, for a piece as for a write (`Found::has_room`). Whatever a client says of the length, no file gets longer than that.
- **The files of all accounts together leave as much of the disk free as they take**, beside `DIAMONDBACK_KEEP_FREE` (`Files::upload_grows`). However many accounts somebody has, others have room for blobs and imports. How long each file is stands in memory and is counted at a start.

Before each 32 MB the disk is also asked for the rest of the file and for what will come of it, as with one that comes at once. The path has 128 bits that nobody can guess, and it is worth nothing without the account's own session, with the password with which it began.

`tools/surface/pieces.py` sends 41 MB through a proxy that takes 8, kills the server 26 times while the pieces come and while they are imported, breaks 20 requests off, and has one hang.
`moving/any_order.rs` sends requests in any order, right ones and wrong ones, of which one may be half done while another comes, with a store and a disk that refuse now and then, starts, new passwords and time in between. After each the disk has what the rows say and nothing else, what is counted is what is there, and somebody has paid for it. 300,000 of these steps found one mistake: two requests at the same time, of which one says a length and the other brings more, left an upload that could never end.
Of 72 mistakes that were planted into all this the tests notice 68, five of them only by never coming to their end. With two of the others something else says the same. The last two are about what a power cut or a disk that takes half of a write leaves.

### An account that is fetched

A file of 5 GB takes six minutes here once it has come, and Cloudflare's tunnel lets through 100 MB and waits for 125 s. So with `DIAMONDBACK_PULL` whoever moves an account here can have this server fetch it from the server that has it (pull.rt). docs/SURFACE.md has the three methods.

**Each file is a job, as if somebody had sent it.** The repository's job has the route of importRepo with another handler: it asks for the DID's document, and then for the body (`Need::Bring`). The body comes from the egress proxy's answer and not from a client's request, and from there on nothing is different: it goes into a file, has a
place for that, costs what an import costs, and ends in the same batch, to which the handler adds that the blobs are next. So a crash finds either no repository or all of it, and the next process knows which. A blob's job has the route of uploadBlob. It gets the body into memory, or into a file if it is a large one, compares it with the CID that the record names, and
then does what an upload does. The account's own purse for uploads isn't touched, nor the 1,000 a day.
Each blob is asked for as one of up to 8 MiB at first, and one that is longer once more, into a file. Not every server says before how long it is. So the egress proxy may let 64 KiB more through than we take (`Egress-Max-Body`), and the client finds out itself that there is more. If the proxy cut it off, that
would look like a line that broke. One that is longer than `DIAMONDBACK_BLOB_LIMIT` counts as missing, whether its server says so first or not.

**`Pulls` says what is next**, on one thread, which does nothing itself but read rows and note, every five seconds, how far each pull is. It gives jobs to the driver and hears of their answers. There are 16 blobs on their way at once at the most, or 11 with a `DIAMONDBACK_BLOB_LIMIT` of 8 MiB or more, as each may have so much in memory, and an account has eight at the most, and no more than half of what others leave.
Accounts take turns. **Two repositories are fetched at a time** (`arrival::PULLED`), with places of their own, so that neither these keep out who sends theirs nor all who move here fill the disk at once. Whoever waits for one has had no failure, and gets the place of one that comes too slowly.

**Whose job it is** says the row `i/g/<began>`, which is there as long as the pull goes on, together with the account's epoch when it began. Each run looks at both, and each batch expects both to be as they were, as with a session and the app password that it began with (`Turn::grant`). So stopPull, a new password and a takedown end all of it within two seconds, also a file
that is still coming. An account that is activated keeps the repository that it has, and still gets its blobs.

**What a stranger with an account can do with it**, and why the setting is off unless somebody turns it on:

- *Choose whom we ask.* Whoever has a DID writes its document. So the URL may only be `https://` and a public name, nothing behind it, and the egress proxy refuses every address that isn't public, as for a did:web. All that goes wrong before there is an answer has one and the same message, or this would say what our network looks like from inside.
  Blobs are only asked for at a server that has just sent a whole repository of this very DID. That is no victim that knows nothing of it, and so a redirect isn't followed either: a server that has its files elsewhere ends the pull, and `problem` says so. It gets 200,000 questions a day at the most, eight at a time, and none any more after 1,000 blobs in a row that it doesn't have, or eight failures in a row, between which there are up to 12 hours.
- *Let us fetch much.* **An answer can be anything, and never end.** If it says that it is longer than the account may have, nothing of it is read. If it doesn't begin as a CAR of one repository does, it ends after 4 KB (`Beginning`). What begins right is let onto the disk as far as an account may have, once it is clear that there is room for that, and is gone when the job ends. A repository costs its points before it is written, 200 KB at a time, whatever comes of it, so an account has some 40 GB of them in a day, and none if it is active. Blobs have 20 GB a day beside that, and `DIAMONDBACK_ACCOUNT_BLOBS` and `DIAMONDBACK_KEEP_FREE` count for these as for any.
- *Name millions of blobs that nobody has.* The walk through the rows goes on from where it was, 4,000 rows at a time, and the bounds above end it.
- *Send slowly.* A repository that comes more slowly than 256 KB in a second loses its place when others want one ("A repository that no batch has room for"). **Two accounts whose old servers send just above that can hold both places for as long as 10 GB take, half a day, and all others who want theirs fetched wait for so long.** They can still send it themselves, as those places are others. What would mend it is that whoever has waited longest gets the place of
  whoever has had one longest, after an hour for example. But a repository that loses its place comes again from its beginning, so an honest one from a slow server would never be through on a server where many move. Two such accounts have so far seemed the smaller harm. A blob has a minute, and one more second for each 32 KiB that it may have, and holds one place of 16. A large one may take longer, in one of the two places for those, and the slowest loses its place when another one waits.

**After a restart** the thread reads `c/p/`. A repository that wasn't here yet comes again from its beginning: no server says how to go on in the middle of getRepo. Blobs go on at the first one that may be missing.
The row counts only those before that one. The next process walks through the others anyway, and counts those that came since the pull began. So `fetched` and `missing` are right whenever the process ends, though the row is written every five seconds.

`tools/surface/pull.py` has two servers and a proxy between them that breaks off, is away, or slows down, and kills the new server again and again while a repository of 41 MB and 60 pictures come. Of 56 mistakes that were planted into this tools/surface/tests/src/moving/pulling.rs notices all.

## The way through to other servers

Every method that isn't ours goes on to another server: to the AppView, or to whom the client names in `atproto-proxy`. A token goes along that the account's own key signed. **Whoever has that token is the account, for one method,
at one service, for a minute.** So this part decides whether somebody can take an account over, and it was written down before the code (proxy.rt, service.rt) with what the reference checks, at 941254a. P is packages/pds/src, X is
packages/xrpc-server/src.

**Nothing goes out unless the operator says so.** Without `DIAMONDBACK_APPVIEW` there is no AppView, and a method that isn't ours is a 400 "No service configured for ..". And a client may only name the servers that the settings name,
until `DIAMONDBACK_ANY_SERVICE=true`: Bluesky's own app sends `did:web:api.bsky.app#bsky_appview` with every request, so on a server without that setting it would reach the real AppView, though nobody had set one.
Another DID is a 400 before anybody is asked for its document.

### What the reference checks, in its order

| | What | Where | We |
|---|---|---|---|
| 1 | The path has a method's name, and nothing else: letters, digits, `-` and `.`. GET, HEAD or POST | X/server.ts:374-382, P/pipethrough.ts:114-123 | the same (`route_of`) |
| 2 | It isn't a method that the PDS answers itself. Those never come here, so no header can send one of them elsewhere | X/server.ts:111-112 | the same, and more: **nothing below `com.atproto.` that we don't have goes on, but for `com.atproto.label.*`**. It gets a 501 (`is_kept` in route.rt); see below |
| 3 | It isn't one of 16 methods that manage an account, in whatever case: 400 InvalidToken "Bad token method" | P/pipethrough.ts:131-134, 799-823 | the same. All 16 fall under 2 as well, so this is a second wall |
| 4 | The session is one, and its scope is one of the usual three. A taken down account's gets no further than `tools.ozone.inbox.*`, where it can appeal. That is by the scope, which every session has that began during the takedown | P/pipethrough.ts:102-109, 149-155, P/auth-verifier.ts:316-357 | the same, and always **before 5**, so that nobody has the server look up DIDs without a login. And a session from before the takedown is a 401 AccountTakedown everywhere, also there |
| 4a | | | the DID in `atproto-proxy` is one that the settings name, unless `DIAMONDBACK_ANY_SERVICE` is true |
| 5 | `atproto-proxy` is `did#service`, with one `#` and no space. The DID's document is looked up, and has a service of that ID with a URL. No header, or an empty one: the AppView, or the moderation service for a list of `tools.ozone.*`, or the report service for createReport | P/pipethrough.ts:361-437, 825-878, packages/common-web/src/did-doc.ts:87-107, 143-155 | the same. What isn't a did:plc or did:web is a 400, and so is a did:web without a document, whatever the reason: the mistake is in the header |
| 6 | An app password doesn't reach `chat.bsky.*` or createAccount, in whatever case, unless it is a privileged one: 400 InvalidToken "Bad token method" | P/pipethrough.ts:159-165, 789-796 | the same |
| 7 | The URL is https, and an origin without a path (undici takes no other). Its host isn't an address outside the public ranges, and its name doesn't resolve to one, which is checked for the address that is then connected to | P/pipethrough.ts:53-85, 444-451, packages/internal/fetch-node/src/unicast.ts:115-187 | the same for all, the operator's own AppView too: the egress proxy (`checkTarget`, `IsPublic`) refuses such addresses for every request, at the lookup and again at the connect. proxy.rt lets no URL through that has a path, a name before an `@`, an address instead of a name, or a name without a dot. A port may be named, as in the reference |
| 8 | The token: `iss` the account, `aud` the service's DID without its `#service`, `lxm` the method as it stands in the path, `exp` in 60 s, `jti` 16 random bytes | P/pipethrough.ts:142-147, 179, P/context.ts:821, X/auth.ts:28-52 | the same |

What a service gets, it can use at no other: whoever checks a service token wants its own DID in `aud` and the method that was called in `lxm`. That holds if somebody's document names another's URL, too: the `aud` is
the DID that the client named, never one that belongs to the URL.

And getServiceAuth (P/api/com/atproto/server/getServiceAuth.ts:32-92) gives such a token to the client itself. `aud` is a did:plc, or a did:web without path or port, with or without a `#service` (38-42). A taken down account gets one
for createAccount only, since it may leave (48-53). 6 and 3 hold here too (57-66, 88-92). `exp` is at most an hour away, and a minute if the token names no method and so is good for all (68-86). Two rules
more are ours: no token for getServiceAuth itself, whose holder could make all others with it, and none for createAccount at this very server, where nobody has to prove that they own an account that is here.

So with `atproto-proxy` a session can do nothing that it can't do with getServiceAuth. **What an app password must not reach is kept from it by 3 and 6 alone**, in both places. So no app password gets a token that names no
method, which would be good for all that it may not name: `chat.bsky.*` without the privilege, and `com.atproto.admin.*` with it too. To leave something out of such a token isn't
possible, as nobody who gets it could see that.

No app password at all gets a token for `com.atproto.admin.*`. The moderation service that the settings name may have its account on this very server, and its token takes down everybody else's (`Auth::Moderator` in auth.rt).
A password that was given to some client to post with must not be enough for that. If the account is on another server, that one decides whom it gives such a token.

The same goes for whatever else takes the moderation service's word here, which now is getPreferences: with its token one reads everybody's, birth dates and all. So for this server as `aud`, `is_moderators` goes by the methods' own `Auth`, and one that comes later is among them. For
another server that method stays free, as an AppView may have it for whoever is signed in. `atproto-proxy` asks the same, for a server whose own DID has a document with a service in it. Our DID in any
other form (`<did>#<name>`, or in other letters) is another server's to `is_moderators`, and it may be, since no token with such an `aud` is taken here: `proven` compares it letter by letter.

An app that somebody let in by OAuth is told no in the same places: it gets no token without a method, none for the moderation service's methods, and none for createAccount either, since whoever allowed it read nothing of that. For all else that goes to another server it needs a permission for the method and the service, `<did>#<name>`
as the header has it, and that is asked before anybody is asked for a DID's document (`proxy::may_ask`).

**Why com.atproto stays here.** Of com.atproto the AppView answers a few methods for everybody (getRecord, queryLabels, resolveHandle) and some for its own operator with a password. The rest is for the
server that has the account, with passwords, codes and keys in the body, and nobody who mistypes such a method, or uses one that came to the reference after us, should have that sent to somebody else, with a token of theirs. What this
costs: Ozone's moderators can't use `com.atproto.admin.searchAccounts` and `com.atproto.temp.revokeAccountCredentials` through us (packages/ozone/src/api/proxied.ts:203, 222). A client that wants one of them asks for a token with getServiceAuth and goes there itself.

### What goes along

Everything that isn't listed is dropped: the client's own Authorization above all, which is its session, Cookie and Set-Cookie, whatever belongs to one connection only (Connection, Keep-Alive, Transfer-Encoding, TE, Trailer, Upgrade), and
X-Forwarded-For.

| | Headers | Where |
|---|---|---|
| To the service | `accept-language`, `atproto-accept-labelers`, `x-atproto-*`, `x-bsky-topics`, `accept-encoding` (`identity` if there is none), with a body `content-type`, `content-encoding` and `content-length`; and our `authorization` | P/pipethrough.ts:167-180, 312-325 |
| To the client | `content-length`, `content-encoding`, `content-type`, `content-language`, `atproto-repo-rev`, `atproto-content-labelers`, `retry-after` | P/pipethrough.ts:721-754 |

The path and the query go on as they came (185). No redirect is followed: the client gets it, without its Location. Of an answer from 400 on only the status, `error` and `message` go to the client, in an answer that we write and without any of
the other server's headers, so nobody can put another page there; a 500 becomes a 502, since it isn't our mistake (466-485, 621-667, 888-912). `Retry-After` is lost with them,
and so are `atproto-repo-rev` and `atproto-content-labelers`. A body that isn't JSON, is longer than 256 KiB, breaks off or is compressed in a way that we
can't read counts as one that says nothing.

Every answer that goes on gets `X-Content-Type-Options: nosniff` and `Content-Security-Policy: default-src 'none'; sandbox`. It comes from our host name with a `Content-Type` that somebody else chose, and any account
can name a server of its own, so without them its HTML would be a page of ours, with this name's cookies and storage.

What fails before there is an answer is always the same 502 "Upstream service unreachable", and a did:web whose document can't be had is always the same 400 "could not resolve proxy did" (did.rt). So nobody learns from us whether a name leads to a
private address, doesn't exist, or belongs to a server that is down. Only if our own egress proxy can't be reached the latter is a 500.
`tools/surface/elsewhere.py` tries that on a server in the harness's container, with the real egress proxy, a dozen URLs that a document could have, and a listener on 127.0.0.1 that has to hear nothing.

The answer to who has a session says `Cache-Control: private`.

### Methods that are ours and go on

- **createReport** is checked like every method of ours, and then goes to the report service, with the body as it came. Whoever is taken down may send one (P/api/com/atproto/moderation/createReport.ts).
- **getRecord** of a repository that isn't here goes to the AppView. It takes no session, so nobody gets to choose: `atproto-proxy` counts for nothing there, and no token and no word about who asks goes along.
  With `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true` it goes there only for whoever is signed in (the next section).

- **getPreferences** and **putPreferences** (prefs.rt) are ours in the AppView's place, since the AppView has no preferences. A client that uses another one says so in `atproto-proxy`, and then has its preferences there: whatever that header has, but for our
  AppView's own name, goes on with a token, past every wall above. So does everything if the settings name no AppView, and then that is a 400 "No service configured for ..". Whoever is taken down doesn't get
  through to another AppView either, as with all methods but those for objecting. A put goes on like any other method.
- **getFeed**, **registerPush** and **unregisterPush** (appview.rt) go on with a token for somebody else than the AppView, whom the request names; see below. These too are nobody's if the settings name no AppView, and then a 400.

### What a stranger can have us ask

**As it is, getRecord and resolveHandle look elsewhere for anybody**, as in the reference: 3,000 times in five minutes for each address (limits.rt), and whoever we ask sees only ours. If the AppView blocked that, everybody here would be without it, and at somebody's home their own app too.

**With `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true` both do so only for whoever is signed in**, by the same rule as for all that is passed on: a session that counts, or an app that an account has let in, and the account isn't taken down (`auth::may_look_elsewhere`). Everybody else hears that there is nothing, and nobody is asked, with an AppView or without one:

- Records and handles of our own are for anybody. The header is looked at only when others would have to be asked, so a token that isn't good keeps nobody from what is here.
- A token that isn't good gets its usual error (400 ExpiredToken, 401 use_dpop_nonce, ..). An app that heard "Could not locate record" when its session is over would show that, and not sign in again.
- The AppView still doesn't hear for whom. The answer says `Cache-Control: private`, as another one could get another.
- **A second wall:** without a session no question starts at the AppView's origin, whatever made us ask, but for what is below `/.well-known/` (`Turn::fetch`). A stranger can name the whole URL of an app (`client_id`), and it could be one of the AppView's methods.
  `accounts/strangers.rs` sends each method that we have, and some that we don't, without a session and with tokens that are wrong or over, by GET, HEAD and POST. Without the setting those two reach the AppView and no other, and with it none does.
- **One way around the wall is left.** A sign-up with a DID and a handle from elsewhere asks for `https://HANDLE/.well-known/atproto-did`, and that is our only question that follows redirects, up to five. The egress proxy follows them, so nobody here sees where they lead. Whoever
  has a DID, the handle's web server, and an invite code if one is needed can so have us send the AppView a GET without anybody's token: once a minute for each handle, and 100 times in five minutes from each address.
  **In the connected form (deploy/common.sh) that can't happen.** The proxy has a list there of what may go out (`-only`), and goes by it for each request and for each redirect. The AppView's methods are in it, but no handle's name, neither in DNS nor for the file, other than that of the
  first account. So the sign-up's question ends at the proxy before anybody could answer it with a redirect. At that one name our own server answers, and it sends nobody elsewhere.

Whoever sends a request without being signed in can still have others asked in these ways, also with the setting. At most 160 of these questions are under way at once, 16 for one address (shares.rt). Whoever waits for the answer to somebody else's question takes none of these places, but one of 1,536 of another kind, 150 for one address. So far only what an app says of itself is waited for like that.

| Method | Who is asked, and what | How often |
|---|---|---|
| describeRepo of an account here | the PLC directory, or the host of its did:web, for its document | once an hour for each account, and once a minute if there is no answer or no document (below) |
| createAccount, after all that we can see for ourselves, so with an invite code that is still good if one is needed | for a DID that they bring, whoever has its document: the directory or the host of the did:web. For a handle from elsewhere, DNS and then `https://HANDLE/.well-known/atproto-did`, with up to five redirects, wherever these lead. For a new DID the directory gets its first operation, if `DIAMONDBACK_PLC_WRITES` is on | 100 in five minutes for each address. Once a minute for a handle that isn't there, and for a DID that there is no document for some 11 times a minute, by the limit for wrong tokens (the next row) |
| uploadBlob with a service token in the name of an account here | as for describeRepo | as often as for describeRepo, and again for tokens whose signature doesn't fit: 10 a minute for each DID, 300 in all |
| Methods for moderators, with a service token in the name of the service in `DIAMONDBACK_MODERATION` | the same for that one's DID. Any other issuer is refused before | the same |
| OAuth, if it is on: `client_id` | that URL, and not at the AppView with this setting | 20 in five minutes for each address, 100 for each host, but for apps that somebody uses |
| requestPasswordReset, if `DIAMONDBACK_MAIL_FROM` is set | the mail server of an account's address | 15 an hour and 50 a day for each address |

createSession asks nobody whose handle it is: it knows only those that are here. With `DIAMONDBACK_DID_DOC_IN_SESSIONS=true` it looks for the document as describeRepo does, but only once the password was right.

**A document that nobody could give us isn't asked for again for a minute** (did.rt), whoever wants it and by whatever method, and each of them hears what the first one heard. That goes for every DID, and not only for one that there is none for, or one with an older document. If there
is neither, as after our start, a stranger's 1,000 describeRepo of one account would else be 1,000 questions, just when the directory has begun to refuse us, and that is how one gets blocked for longer.

| What came | What it says of the DID | An older document | For this minute |
|---|---|---|---|
| 404 or 410. From the host of a did:web any status that is neither a 2xx nor a redirect, and that it doesn't exist or doesn't answer, unless we have an older document | there is no document | is forgotten after a status or if the host's name is gone | "there is none". A token in its name gets a 401 |
| 5xx, 429 and any other status, no answer in 3 seconds, no way out of here | nothing | does until it is a day old | "nobody can say". A token in its name gets a 500: it may be good, and whoever hears a 401 thinks that it isn't, and doesn't come again |
| a 200 with what isn't this DID's document | nothing | the same | a 401, as at the first time: that doesn't end by itself |

A failure is never kept as "there is none", or a directory that is busy for a moment would have good tokens called wrong. Both last the same minute, since for whoever asks us they cost the directory the same. A `Retry-After` isn't looked at.

- **The memory has a bound**, and it is one for all of these: 10,000 DIDs and handles of up to 300 bytes. When a stranger names more, the older half goes. A longer one is asked for each time. No host has a name as long as that, so it can only be a
  `did:plc:` that nobody has, which a sign-up may name, and those have their limit (below).
- **What is left** goes by the DID. Whoever asks for each account here causes one question a minute for each, and whoever signs up with another DID each time 100 in five minutes from each address. While the first question for a DID has no answer yet, for 3 seconds at most, others may ask it
  too: 16 from one address, 160 in all.
- **What an owner notices**, for up to a minute after the directory is back, and only if we had no document that is less than a day old: describeRepo of the account says 400. A session comes without its `didDoc`. A service's upload for the account (uploadBlob with a service token,
  as the video service sends it) gets a 500 and has to come again, and so does an order of the moderation service. The same goes for what an app sends through us to a service that is named by `atproto-proxy` and isn't in the settings.
- **Nobody who has just put a document in its place waits because somebody else asked before.** What needs a fresh one doesn't look at this memory: activateAccount and updateHandle with a did:web, and the end of a sign-up. createAccount with a DID has to know the key before it knows who asks, so
  anybody can send one in the name of whoever is about to come, a moment too early. It asks all the same, for a 404 as for a failure, 10 times a minute for each DID and 300 times for all, together with what wrong tokens cause (`auth::prove`, `Limits::may_ask_again`).
  Who has used these up in somebody's name keeps them waiting for a minute at most, however long they go on: each of theirs asks for the document too, and the first after it is there finds it for everybody.
- **With handles it isn't so.** One that led to no DID isn't asked for again for a minute by anybody, so a sign-up or updateHandle with a name whose DNS entry is new can fail for up to a minute if somebody asked too early.

**Whoever is signed in** can have us ask as much as we answer: 3,000 requests in five minutes from each address, and there is no number for the account, only 32 that are passed on at once and 8 questions (shares.rt). Most are one request to the AppView. getFeed is two. The six methods of after.rt are up to six, while the AppView hasn't
seen yet what the account has just written: for what new posts quote three at most for feeds and lists and one for posts, and in a thread one for what is above it.

### An account's preferences

They have a birth date in them, and what somebody doesn't want to see. **An app password neither sees nor sets `app.bsky.actor.defs#personalDetailsPref`**, whether or not it is a privileged one, nor does the session of an account that is taken down, whose scope
doesn't say with what password it began. The rest is theirs, and three answers to how old somebody is (over 13, 16, 18), which are worked out from the date with every answer and which nobody can set. What a put may not set it leaves as it is, in front of what
it sets. A put expects `a/` and `n/` as it read them: otherwise an app password could write back the birth date that the owner has just changed.

The moderation service may read all of it, with a token of its own and `did` in the query, which no lexicon has (P/api/app/bsky/actor/getPreferences.ts:62-66). If something about its token is wrong it hears what a session would, 400 "Token could not be verified",
since we can't know which of the two it was meant to be; and it is looked at only if it names the service that the settings name, so nobody else's document is asked for.

`tools/surface/appview.py` asks our server and the reference the same things about them, and compares status, body and what the AppView heard.

### A token for whom the request names

**getFeed.** A feed is made by a server of its own, and the AppView asks that one with the user's token. So the token isn't for the AppView: its `aud` is the DID that the feed's record names, and its `lxm` is `app.bsky.feed.getFeedSkeleton`
(P/api/app/bsky/feed/getFeed.ts:33-54). The record comes from the AppView, which is asked as from nobody, and never from whom `atproto-proxy` names: that one would choose for whom the token is, and get it. What the AppView says if it doesn't have the record
goes to the client. A record without a DID is a 400, as no token is signed for any other text. The request itself then goes on as any other does, to the AppView or to whom `atproto-proxy` names, with all the checks above.
Whoever wrote the record chooses for whom the token is, but not who gets it, and with this `lxm` it is good for nothing but a feed's list of posts.

**registerPush, unregisterPush.** A client says in the body which service is to send its notifications: `serviceDid` (P/api/app/bsky/notification/registerPush.ts). The token is for that DID and this method. It goes to the AppView if that is the one, and
otherwise to the `#bsky_notif` of its document, which has to be a `BskyNotificationService`. `atproto-proxy` counts for nothing here. **Another service than those in the settings is asked only if `DIAMONDBACK_ANY_SERVICE` is true**, as with that header, and
the URL has to pass the same checks (`origin_of`, and the egress proxy). Nothing of the request's headers goes along, and the client hears of the answer only what went wrong, if anything did. A session that waits for its sign-up may register, but not
unregister, as in the reference.

### What an account has just written

The AppView hears of a write a moment later. An app that asks for its timeline right after a post wouldn't see that post, so the reference puts it into six answers itself (P/read-after-write, V below). after.rt, news.rt and views.rt do that here. It goes by the answer's
`atproto-repo-rev`: up to there the AppView knows the account's repository. **Without `DIAMONDBACK_APPVIEW` none of this happens**, and the six methods are like any that nobody here knows (`without_an_appview_there_is_nothing_to_add_to`).

| | What the reference does | Where | We |
|---|---|---|---|
| 1 | Checks the parameters by the lexicon first. getProfiles, getPostThread and getTimeline take `name[]=` and `name[0]=` for `name=` | X/util.ts:117-154, P/api/app/bsky/feed/getTimeline.ts:26-30 | the same (`is_loose` in route.rt) |
| 2 | Passes the request on as any other, with all the checks above, to whom `atproto-proxy` names | V/util.ts:47, P/pipethrough.ts:92 | the same, but asks for gzip or nothing, since that is what we can read |
| 3 | Leaves the answer alone if it has no `atproto-repo-rev`, or isn't JSON | V/util.ts:49-55 | the same |
| 4 | Reads up to 10 records, of any collection, whose rev is later, the oldest first. If the account has none that is as old as that rev, it does nothing: the account has moved here, and the AppView knows another history. Without any later one the answer stays as it is | V/util.ts:64-65, P/actor-store/record/reader.ts:284-339 | the profile, and what is later among the 20 posts with the last keys, whatever else was written. For something old it looks at those and at the account's first 100 records. A post that is taken down, or that its lexicon refuses, isn't shown |
| 5 | Reads the whole answer, and leaves it alone if it isn't what the lexicon says | V/util.ts:67-77 | leaves it alone if what we need of it isn't there |
| 6 | getProfile, getProfiles: the new profile's name, description and pictures replace those of the account's own view | P/api/app/bsky/actor/getProfile.ts:34-43, getProfiles.ts:38-54 | the same |
| 7 | getActorLikes, getAuthorFeed: the new name and picture on the account's own posts. getAuthorFeed only if it is the account's own feed, by its first item | feed/getActorLikes.ts:35-63, getAuthorFeed.ts:33-84 | the same |
| 8 | getTimeline, getAuthorFeed: new posts, each before the first one that is older, if they are newer than the last one | getTimeline.ts:38-50, V/viewer.ts:98-125 | the same |
| 9 | getPostThread: new replies, as the first ones of what they reply to | getPostThread.ts:90-181 | the same |
| 10 | getPostThread of a post that the AppView doesn't know yet (`NotFound`) and that the account has just written: the post itself, new replies to it, and what is above it, for which it asks the AppView | getPostThread.ts:45-84, 196-259 | the same |
| 11 | The view of a post has counts of 0, the account's name and picture, and a view of what it embeds: pictures and links, and what it quotes, for which it asks the AppView with a token of the account | V/viewer.ts:127-243 | the same, with one question for all quoted posts, and at most three for feeds and lists. Pictures are at `DIAMONDBACK_APPVIEW_IMAGES`, a URL with a `%s` each for the kind, the DID and the CID, or else come from our own getBlob |
| 12 | The answer then has `Atproto-Upstream-Lag`, how long ago the oldest of the new records was written, in ms, and neither `atproto-repo-rev` nor `atproto-content-labelers` | V/util.ts:93-105 | the same |
| 13 | Whatever goes wrong in this, the client gets the answer as it was | V/util.ts:84-90 | the same (`Job::fail`), also if too many are at it |

This is a kindness, so it must never cost the client its answer, nor the server much:

- Whether the account has written anything since is asked on the event loop, from the head of its repository, which is in memory (`after::hold`). An answer that needs nothing goes on as it comes, unread.
- Any other is read as a whole, up to 10 MB, and then the handler runs again, with it in `turn.facts.theirs` and on a thread that may wait. 16 of them may be here at a time, and 4 for one client. Beyond that they go on as they are. So does one with more than 4 MiB when it is
  unpacked, 512 levels or 262,144 values.
- **No index by rev is kept**, as it would cost every write something. The keys of posts are TIDs, so the last ones are the newest, and that is read from the tree, at most 256 KB of it. Who writes more than 20 posts before the AppView hears of any sees the last 20; a post whose key was made up
  isn't found if it doesn't sort among them.
- A name is put into each of the account's posts, so its length counts a hundred times. That is why a profile has to be what its lexicon says, 640 bytes at most, and one that isn't, written with `validate: false`, counts for nothing here. Only pictures from before blobs had a type, which
  no lexicon has any more, are taken as they are: such a profile comes along when an account moves here.
- What we ask the AppView for is no answer to the client, and nobody but the operator's own AppView is asked for it, whomever `atproto-proxy` names. An answer to it has at most 1 MiB. If one of these questions fails nothing is added, but for what is above a new post.

An answer in which something was put has an `ETag`, like all that we write, and one that goes on after all has none, like all that goes on.

### How it runs

A handler ends with `Stop::Pass(Passage)`, which has the method, the URL and the headers, and the driver does the rest. A request's body goes on as it comes if it is longer than 64 KiB or nobody says how long it is, and so does an answer's: at most
256 KB of one wait in memory, and count as the client's. Our 10 MB, 10 s until the answer begins (60 s with a body) and 30 s for a pause are the most.

**After 120 s it is over**, counted from the start of the request to the last byte of the answer, whoever is slow. The limits above count only the other server's time and not the client's, who may not read its answer.

**A client that sends its body slowly loses its place sooner** (pace.rt), or a head alone would keep one for those 120 s. It may keep us waiting for 10 s at a time, and in all for 10 s and a second more for each 16 KiB that came. Time counts only while there is nothing
to send on, so nobody pays for another server that reads slowly. http wakes a source only when something comes, and a silent client sends nothing, so the thread of later.rt wakes it when its time is up. If it looks more than a second later than that,
the program stood still or had far too much to do, and what the client has sent since may be here unread. So that wait counts as none, and the client has as long again. A body has 10 MiB at most (`DIAMONDBACK_PASS_LIMIT`). One that says that it is longer goes nowhere, and one in chunks
is counted: the connection to the other server then breaks off within the body, so that one can't take it for a whole one. The client hears 413 or 408 from us, unless the other server has answered before.

*To look at before anybody has requests passed on on a public instance:* the 10 s are short for a phone. One that has no signal for as long while it sends a body over 64 KiB gets a 408, though it would have gone on. Nor does its own time end when the signal is back: its kernel
tries again after a wait that doubles each time, so it may be silent for about as long once more. Bodies that end here have 300 s (http's `pause_ms`).

An answer that may lack something is read first (above), and the driver runs the handler again instead of answering. If it breaks off before its end the client gets a 502.

How many there may be (shares.rt): 512 with a session, of which an account has at most 32 and an address 64, and 128 without one, for getRecord, of which an address has 16. Nobody gets more than an eighth of what is free, either. So one visitor
with many accounts can't keep out the others, nor strangers those who have an account. Beyond that it is a 503 with `Retry-After`. An answer keeps its place until its end, until its client has left, or until its 120 s and 5 more are over.

What ends then is the place and the connection to the egress proxy, not the client's own. A client that reads nothing keeps that one, and what waits in memory for it, until http's `pause_ms`, 300 s after its last byte went. So places can be given out anew two and a half
times before the first such client is gone: in a test there were some 1,030 such answers at once, with places for 512, and the server had 448 MB instead of 231. What waits counts for its client all that time, but whoever has a /56 at home is 256 clients, since we count by /64.

The answer to a POST doesn't wait for the disk here: nothing of ours was written for it, and what was read, a session and a key, is older than the session's token.

## Spaces

A space is a place for records that only some may read. One account is its authority: it made the space, and the space's name (`at:space/<authority's DID>/<type>/<key>`) has its DID. Everybody who writes there has a repository for that space at their own server, and
the authority's server keeps the list of who has written what last. So an app that wants all of a space asks the authority who the writers are, and then each writer's server for their repository. The code is in `spaces/`; the arithmetic, the tokens and the files are in crates/space.

**Two roles, one server.** An account here can be a writer in a space, its authority, or both. The rows of the two roles are apart, and a request that touches both sides writes both in one batch, if both accounts are here.

### Off, on, and off again

`DIAMONDBACK_SPACES` is off if nobody sets it, as with it other servers are asked and told things. Without it every method of com.atproto.space and com.atproto.memberspace is a 501, whoever asks, as a method that we don't have.

**Whoever turns it off after spaces were used loses nothing.** The rows stay where they are, and nobody can read them, also not their account. Blobs that only a space names stay, as a public record that gives one up still looks whether a space names it. What other servers still have to hear waits, and its time runs on: a write that they didn't
hear of within a day, and what a syncer didn't within three, they find out by asking (above, "The courier"). What was deleted a moment before goes, as the sweep looks after that with or without the setting. An account that is deleted takes its spaces along. Turned on again, everything is there as it was (tests/src/spaces/switched.rs).

### What is private, and how it stays so

Nothing of a space is in the account's public repository, in a commit or in an event: it is all in rows (`z/`), and rows are in no export of the store ("Base and top" there: "Not in the CAR, so that no export can touch them"). What reads such a row is in `spaces/`, and this is who gets it:

| Who | What |
|---|---|
| the account itself, with its own password's session, or as an app with a scope for this space | its own repository there. As the authority also the policy, the members and the archive of these |
| whoever has a space credential | the repositories of all writers in this one space, and the authority's list of writers. Never the members or the policy, unless the policy says that they are published |
| the operator's password | what the account's own reads give, as with com.atproto.sync |
| an app password, the moderation service, a session of another account, nobody | nothing. A repository that is there looks as one that isn't |

- **com.atproto.repo and com.atproto.sync don't know spaces**: getRecord, listRecords, describeRepo, getRepo, getBlocks, listBlobs, getBlob, the firehose, and what is passed on to the AppView. A blob that only a record in a space names is BlobNotFound in sync.getBlob, and isn't in its list. If a public record names it too, it is public.
- **Answers** have `Cache-Control: private` and `Vary: Authorization`, as every answer to somebody who is signed in. Those with a MAC vary by `Accept-Signature` as well.
- **The log** has the numbers of accounts and never a DID, a space's name, a member, a record's key or a token: who writes where, and who reads what, is nobody's business there either.
- **The account's status** (`checkAccountStatus`) doesn't count blobs that only records in spaces name, as any app may ask for it.
- **An app that may do nothing in a space** hears the same whatever is in it. `putRecord` names both permissions that it could need, and `clearRecords` all collections, before either has looked.
- **Whether there is such a space** nobody hears who may not get in: `SpaceNotFound` from authorizeSpaceSync, and `Forbidden` from notifyRepoUpdate, whichever it is. If an app of somebody else's manages the space, it is asked first, and that takes time. So each refusal of authorizeSpaceSync goes out after 4 seconds, and the app has 3 for its answer
  (`Facts::not_before`). Only that a space was deleted is said to everybody for a week, as syncers have to hear it.
- **The moderation service** hears nothing of what is in a space, with one exception that is meant: about a blob whose CID it names it hears whether the account has it, and can take it down, also if only a record in a space names it. Unlawful pictures that are known already have to be found and taken down wherever they are. Nobody finds out in this way which
  space it is in, or which record.
- **Other servers** hear of a write in a space only this: the space's host gets the writer's DID, the rev and the digest of the set hash. The syncers that the authority let in get the same. No record is ever sent by us.
- **No swap file, no cache**: `rows.rs` of the store keeps small rows in memory that were read lately, as of all others.

### Rows

`<number>` has 8 hex digits, and `z/all` says which is next. A space has one number for what its authority keeps, and another one for the repository of the account in it (`data`). **A number is never used again**, and that is what makes large things small: to clear a repository, to delete a space or to
put an imported repository in the place of the old one takes one small batch that names another number, or none. What lies below the old one counts for nothing from then on, and goes piece by piece (`z/g/`).

**Owner = an account**

| Key | Value | |
|---|---|---|
| `z/all` | next, count | the next number, and how many rows `z/s/` there are, with those of deleted spaces. Whoever makes a space expects this row as they read it |
| `z/s/<space>` | number, data, created, deleted, since | a space in which the account has a repository, or whose authority it is. `<space>` is its name without `at:space/`, so they are in the order of listSpaces. A name of over 900 bytes is cut there, with its SHA-256 behind it, and stands in the row as `name`. `number` only for the authority. A space that its authority has deleted keeps this row for 7 days, with `deleted` and without numbers. `since`: there was one with this name before, and credentials that were made before this moment are for that one |
| `z/p/<number>` | the policy, as its lexicon has it | with all defaults filled in |
| `z/a/<number>` | rev, members, writers, receivers, changes | the space's rev, how many there are of each, and how often anything of it changed. Whoever changes the policy, the writers, the members or who hears of them expects this row and writes it |
| `z/m/<number>/<did>` | read, write | a member. DIDs of over 900 bytes as above |
| `z/w/<number>/<did>` | rev, data, at, removed | a writer, with the newest rev of their repository that we have heard of, the digest of its set hash, and the space's rev when that was. `removed`: when it was taken off the list. It stays for 72 hours after that, as syncers have to hear of it |
| `z/c/<number>/<rev>` | the writer's DID, as text | the same in the order of the space's revs, as listWriters gives it. One row for each writer, at the last |
| `z/n/<number>/<hash>` | endpoint, token, until, known, told | who wants to hear of writes. The hash is of the endpoint, which is only a server's `https://name`, and the token. `known`: it reads for an account that the policy names |
| `z/h/<data>` | rev, hash, count, ops | the account's repository in the space: its rev, the state of the set hash (2,048 bytes), how many records, and how many rows `z/o/`. Every write expects this row, so there is one after the other |
| `z/r/<data>/<collection>/<rkey>` | CID (36 bytes), rev (8), the record | a record. Not a map, as it has a record of up to 1 MiB in it |
| `z/o/<data>/<rev>/<index>` | key, cid, prev | the log of operations, for listRepoOps |
| `z/b/<data>/<cid>\0<mark>` | empty | a record names this blob. The mark is half of the SHA-256 of its path, as hex: a path can have 800 bytes, and a record can name ten thousand blobs |
| `z/u/<cid>/<data>` | empty | a record in this repository names this blob. So whoever removes the last public record that names it finds out whether a space still does |
| `z/t/<number of the space>` | rev, data, tries, due, ends | the space's host hasn't heard of the newest write yet. A space whose authority is elsewhere has a `number` for this too |
| `z/y/<hash>` | space, endpoint, token, what, at, tries, due, ends | a syncer has to hear that the space was deleted, or that its time is over |
| `z/g/<number>` | empty, or how many parts there are | nothing below this number counts any more, or not yet: an import is writing it |

**Owner 0, the server**

| Key | Value | |
|---|---|---|
| `z/d/<due>/<account>/<key>` | empty | a note to look at the row with this key of this account, at this time: `z/t/`, `z/y/`, `z/g/`, a removed `z/w/`, and the `z/s/` of a deleted space. For the server's own `z/x/` the account is 0 |
| `z/x/<hash>` | until | a credential that its authority has revoked. The hash is of the space and the credential's `jti` |

An older program knows none of these. It leaves them, and they go with their account. A blob that only a space names has no `x/` there: it doesn't go, since nothing looks at a permanent blob but the end of a record that names it. **But if a public record that names the same blob goes there, the file goes too**, and then the space's record names a blob that isn't here.

### A write, as one batch

createRecord, putRecord, deleteRecord, applyWrites, clearRecords, and the records that the server writes itself for a published policy:

1. The writer's side: the records' rows, one operation for each write, the set hash with the new rev, and the rows of blobs. `z/s/` and `z/h/` are expected as they were read.
2. If the space's authority is here, and its policy can be judged by rows: the writer's row, the space's new rev, and who has to hear that their time is over. The authority's `z/a/` and `z/p/` are expected.
3. If the authority is elsewhere, or a managing app has to be asked: the row `z/t/` with its note. So nothing that was written is forgotten by a kill, and the courier (below) sends it as soon as the batch is on disk.

The answer goes out when the batch is durable, and doesn't wait for another server, unlike the reference's, whose client waits up to 10 seconds for a host that doesn't answer.

**The policy says who counts as a writer, and never who may write.** A member without write access can write into their own repository here, as in the reference: their own server doesn't know the members. The authority's server doesn't take them into the list then, so nobody asks for it.

**The log of operations** has 10,000 at the most, and the oldest go first. Its lexicon allows that: a syncer whose last rev is further back gets the rest, finds that the set hash isn't the commit's, and fetches the whole repository. A batch with more than that empties the log.

**Blobs** have one row `f/` as ever, whoever names them. Public records and spaces may name the same one, and each side has to see the other: a batch that takes the last name on its side away looks whether the other has one, and expects the row that says so, and a batch that adds the first one on its side writes `f/` again as it was. So of two at once the second gets a
Conflict. That goes for two spaces as well. In the first version each side only expected `f/`, which neither wrote, and a blob that both gave up at the same moment stayed for good.

A request names each blob once, however often its records do, and what the rows of blobs will take is weighed before they are made (`spaces::blobs::USE`): a megabyte of references would make a hundred of rows and maps. Over 32 MB it is a 413.

### What goes piece by piece

`spaces::ended::sweep` removes what is below the numbers in `z/g/`, some hundred rows with each batch, right after the batch that ended them, and at each start whatever a kill has left. Blobs that nobody else names go with it. The rows of deleted spaces go after a week, those of removed writers after three days.

### A space and its repositories as files

An account that moves takes both along: exportSpaceMeta and getRepo here, importSpaceMeta and importRepo there. All four are STAR files, which crates/space reads and writes as they come.

**importSpaceMeta** takes the place of the policy, the members and the writers, and of nothing else. What comes is looked at piece by piece, and each becomes a row's worth of what we keep or ends the import, so no file makes us hold more than the largest space there can be. In the first version it held the values until the end, and a megabyte of zeros is
32 of values. The file may have 12 MB: 20,000 members and 50,000 writers with DIDs of did:plc take 8, and all of it goes into one batch.

**importRepo** takes the place of the account's repository there. A file of over 1 MB is read twice. The first time nothing is written: whether it is right is clear at its end, where the hash of all records has to be that of the commit, and what its rows will take is added up and paid for, as for com.atproto.repo.importRepo. The second time its records go below a new
number, in parts of about 8 MB of rows, and before each part the import waits until the store has caught up (`large::wait_for_store`). The number has a row `z/g/` from the first part on, and the last batch takes that away and names the number in `z/s/`. Until then everybody reads the old repository. The records that the server writes itself for a
published policy come from the rows here and never from the file.

While an import is at work its number is in a list in memory (`Courier::place_of_import`). If the job ends for whatever reason, or the process, the number isn't there, and the sweep takes what there was of it within seconds. It marks `z/g/` first, which each part expects, so no import can go on into what is being removed.

| Measured, with --checked and 3 GB | Time | Memory at the most |
|---|---|---|
| 264 MB, a million records | 10 s | 372 and 484 MB |
| 98 MB, 1.3 million references to blobs, all of them to others, below paths of 800 bytes | 17 s | 548 MB |
| 228 MB, three million of them, without rate limits. With them it is a 413 | 50 s | 876 MB |

If the space is somebody else's, its host hears the new rev, once the account is in use here.

### The courier

One thread (`spaces/courier.rs`) sends what other servers have to hear, through the egress proxy like everything. Each message is a job of its own, as if somebody had asked for it (`Job`, with a route that no request reaches), so it runs again from the start after each answer, and a test supplies the answers from a table.

| Message | To whom | If it fails |
|---|---|---|
| notifyRepoUpdate: this account wrote | the space's host, at the endpoint `#atproto_pds` of the authority's document, with a token that the writer's key signed | after 1, 2, 4 .. 60 minutes, for 24 hours. A newer write takes its place, with a day of its own. 4xx but for 408 and 429 ends it |
| managedspace.checkAccess | the managing app, before a write or a credential counts | no answer is no refusal: the write is tried again, and who is told of writes stays that. But whoever asks for a credential hears what somebody hears who may not have one |
| notifySpaceUpdate with a write or a removal | each syncer whose time isn't over | nothing. The next one shows them the gap, and listWriters has all |
| notifySpaceUpdate: the space was deleted, or your time is over | the same | after 1 minute, 10, 1 hour, 6, 12, 12 .. for 72 hours |
| confirmRegistration | an endpoint that wants to be told, before it gets a row | the request fails. 3,000 an hour for one server |

**Whose turn it is.** 64 messages are under way at the most, 4 to one server, and 16 of one account, be they updates or have a row. 16 of the 64 places are for accounts that have none under way, so a few busy ones with slow syncers don't make all others wait. `due` passes by the messages that can't go now, 2,000 notes at a time, and goes on behind them the next time.
To which server a message with a row goes turns out when its job asks; if that server has its four, the message stands by until one of them is through.

Updates have no row and wait in memory, 1,000 of one authority and 10,000 of all, and one for each space, syncer and writer: a newer one of the same writer takes the place of the one that waits. It names the rev before it, so the syncer sees that it has missed something, and listWriters has it. Over the 1,000 the oldest are lost, which comes to the same.

The courier asks through the egress proxy, as everything does. How often one host is asked for a file, or for a DID's document, is that proxy's business and that of did.rs.

**Accounts that go.** What an account that is deleted still had to say goes with its rows, and the notes about them when their time comes. Its syncers hear from the `#account` event that there is nothing left. One that has moved away is turned off here, so its messages wait, and end after a day or three: the new server has imported its repositories by then and has told
their hosts. An authority that has moved is the next paragraph (tests/src/spaces/notices.rs has all of these).

While an authority is taken down or deactivated its syncers hear nothing, and what is owed to them waits. It may be in use at another server by then. So a write here is also told to the server that its document names, if that is another one, and the document is asked for anew for that: the one in memory is from
before the move for up to an hour.

### Who comes with what

`Auth::Reader`: a session of the account's own password, an app, the operator, or a credential. `Auth::Credential`: only that. `Auth::Server`: a service token for any audience, which the handler checks. A credential takes, in this order: its shape, its signature by the key in the authority's document, the header `Atproto-Space-Audience`, the request's
signature by the key that the credential names, that nobody has revoked it, and that it isn't from before the space was deleted and made again. The last is only known where the authority lives: another server that has a writer's repository takes such a credential until its ten minutes are over. The document is asked for again once if the signature isn't right, as for service tokens.

A delegation, a credential and an attestation are signed with the same keys as service tokens, and are refused as such by their `typ`.

Delegation tokens and client attestations are good once. Which ones came is in memory until they end, as with DPoP proofs. One that was made before the start of the process is refused, since nobody can say whether it was used, so only what was made in the last 5 seconds before that could be used again (OAUTH.md, "Spaces").

### What an account may have

| | Limit | Reason |
|---|---|---|
| writes | 5,000 points an hour and 35,000 a day, apart from those for public records, with 3 for a create, 2 for an update or a member, 1 for a delete, and more for much | the reference's, and what a batch weighs |
| spaces | 10,000, with those that were deleted in the last 7 days | listSpaces and `z/s/` |
| a policy's allowed apps | 32 KB of names | it is read for each credential and each write |
| a DID of a member or a writer | 300 bytes | did:web has 269 at the most |
| what an app may not do | is paid with the points of its grant, for all methods of spaces, and never with the person's | an app that somebody has only signed in with could keep them from writing |
| members of a space | 20,000 | a change of `publishMembers` writes a record for each in one batch. 12 MB of the 32 that a batch may have |
| writers of a space | 50,000 | with `publicWrite` anybody can be one, and DIDs cost nothing |
| who hears of a space's writes | 200 | each write is a request to each of them. When all places are taken, a new one gets that of one whose time is over, or of a stranger, from the server that has most. That one is told that its time is over, and may come again. Syncers that read for somebody whom the policy names only make room for each other; a stranger gets the
credential then and isn't told of writes |
| operations in the log | 10,000 | above |
| a record | 1 MiB as CBOR | the reference's |

### What a stranger can have us do

| | How much |
|---|---|
| ask for a credential (authorizeSpaceSync): a DID document for the delegation, a client's metadata and keys for the attestation | the places of strangers ("The lanes"), and what each app may cost (OAUTH.md). What it writes costs points of its own: 2,000 an hour for each account that is named and each address of a stranger, ten times that for all of them in one space, and strangers use up nothing of what members have |
| have us send a request to an endpoint of theirs (confirmRegistration), which tells them nothing that they don't know. A public space is enough for that | the same places. The egress proxy goes to no private address |
| write rows in the name of a DID that they have: notifyRepoUpdate, if the policy lets them in | 1,500 an hour and 10,000 a day for each DID, 20 times that for all writers of one authority, and one row for each writer |
| revoke credentials of spaces that are theirs | 1,500 requests an hour and 10,000 credentials for each DID, 10,000 that are told to one account here, and 100,000 for all. Each is there for an hour. Only if that account has written in the space: otherwise the credential opens nothing, and nothing is kept |
| learn whether an account has a repository in a space, or whether a space exists | no: RepoNotFound or SpaceNotFound, whichever it is, and `Forbidden` for a write |
| keep others from a public space, or fill what waits for all | no: places, points, turns and what waits are shared as above (tests/src/spaces/review.rs and turns.rs) |

### What a kill leaves behind

| It dies | Then |
|---|---|
| before the batch is durable | nothing was written, and nobody was told anything |
| after a write, before the space's host has heard of it | the row `z/t/`: it is sent at the next start |
| after a write, before the syncers have heard of it | they don't hear of that one. The next update has a `prevSpaceRev` that they don't know |
| between a deletion and the sweep, or in the sweep | `z/g/`: the next start goes on |
| in the middle of an import | the repository from before, and `z/g/`: what there was of the new one goes at the next start |
| between the deletion of an account and the end of its messages | their rows went with the account, and the notes go when their time comes |
| while a write here is still to be told to an authority that is moving | the row `z/t/`: the courier asks for the document anew, and tells the server that it names |
| while a message is under way | it goes out again. Whoever gets it twice sees the same rev |

### After a restore

The data are from some time ago then, and syncers and hosts of spaces may know something newer of an account. A syncer asks for what came after a rev, and would hear nothing before the next write. So each repository in a space gets a new rev, later than any from the time that is lost, with the records that there are, and its host is told
(`spaces::restored::again`). Whoever has something newer sees that the hash is another one, and fetches all of it. The log gets no operation. What the authority's list has lost comes back with each writer's next write.

## What the tests of accounts notice

Each rule that this page has for accounts, sessions, codes, addresses, limits, lanes and the way through was broken once, in a copy, and the whole suite ran against each of these 811 versions. 54 of them were in files that imports go through.

| | |
|---|---|
| noticed at once | 710 |
| noticed by a test that was written for it | 68 |
| nothing changes that anybody could notice | 25 |
| **no test** | 2: that the log says each minute how many requests were refused, and how often the thread looks for warnings that are due. Both would take a test some minutes of real time |
| ended by its limit of time or memory | 4: two let the lanes wait for ever, one did so after five tests had failed, and one ate all memory |
| didn't compile | 2 |

The same for the 60 rows that a batch expects in these files: 48 were noticed at once when one was taken out, two by a test written since, and one only by the watch that looks at every batch of every test (tests/src/expected.rs). For the other nine another expectation
catches the same. That watch by itself notices 45 of them.

Where this is weakest:

- **One test each.** Of 754 broken versions for which that was counted, 328 were noticed by exactly one test, and so were 35 of the expectations, by one that lets somebody else in at just the right moment. So whoever takes out or loosens a test of accounts should break
  what it is for, and see whether another one notices.
- **The time of the server's threads.** Warnings, logs and what is swept are tested by calling them. No test waits until a thread does so by itself.
- **What follows on what, and two at once.** Each of these versions broke one rule. What went wrong for real was mostly between two of them. The next part is for that.

### In any order

`tools/surface/tests/src/sequences.rs` lets several people, the operator and whoever has stolen something do one thing after the other, at random, and in every second step two at once, which get in each other's way as the store's stand-in can have it. There are 39 kinds of
steps: signing up, also with a DID that was here before, in and out, app passwords, every code that comes by mail, guesses at them, another address with and without one, off and on, the end, what the operator can change, takedowns, an app by OAuth, uploads with a token for
this server, time that goes by, warnings, and a new process. After each step

- the answer, the mails and the events have to be what a small model says of who may still do what (`sequences/model.rs`), or, of two at once, what it says for one of the two orders;
- every token, password and code that anybody ever got is tried for whatever it could be good for, on a copy of the rows, and so is one address or handle that should be free. What is refused has to write nothing.

The model goes by these pages, docs/SURFACE.md and the reference, and its comments say where. In one place it goes by our own code, and there it only notices that something changed ("By our own code").

A sequence that fails is made shorter until every step in it matters, and printed with its seed. Then it becomes a test of its own. The suite has the seeds 0 to 63, of 40 steps each, in four tests (`in_any_order` and three more), which take less than ten seconds. More of them by
hand, on four threads:

```
SEQUENCES=0..2000 LENGTH=40 tools/limited -m 16 -t 1500 tools/surface/check.sh test -p tests --lib -- sequences::many --ignored --nocapture
```

They found five faults that no other test had, each in a request that meets another one. To see what they notice, 16 faults that this server really had were put back into a copy, one at a time, and up to 4,000 sequences ran
against each. Eleven were seen: eight within the first 25 sequences, and the others after 384, 620 and 3,562. **Five were not.** Those take a chain of rare steps or a change at just
the right moment, and each has a test of its own. Since then the steps are chosen so that they meet more often, and that count hasn't been made again.

What they leave out: sessions and tokens don't get older, and there are no rate limits but those for mails, so that nothing depends on where somebody comes from. Time passes and warnings go out between two steps and never within one. There are no imports, invite codes,
changes of keys or submitPlcOperation, and never three at once.

## What isn't here yet

OAuth is there, and off. OAUTH.md has its rows (`o/`), and what each method asks of an app. Mail goes through the egress proxy (mail.rt, conformance/README.md), which knows the mail server.
