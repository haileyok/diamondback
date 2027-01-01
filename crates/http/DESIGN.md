# http

An HTTP/1.1 server and client, and WebSockets, on event loops. For whoever has to decide whether to trust it. Everything here was read in the code or measured, and says which where it matters.

## In one page

- **One thread for each event loop, and none for a connection.** A connection stays on the loop that accepted it. Handlers run on that thread and may not wait: what takes long goes to another
  thread together with its `Reply`.
- **`http_wire` reads and writes the bytes and is proved. This crate is the loop around it and isn't.** It has no contracts and no theorem. It is in the Rust dialect: a bad index or an overflow ends the process
  instead of overwriting memory, so a mistake here can stop the server for everybody, or mix up two answers, but not corrupt memory. "What is proved, and what isn't" has the five things that have to be right here.
- **Nothing is read before there is room for it, and nothing is asked of a source before the client takes it.** So a slow client slows whoever feeds it, and memory doesn't grow. All that a connection holds is counted, for
  its loop and for its client.
- **When something runs out, those who don't get on go first.** Whoever sends or takes 4 KiB a second gets on. For places the idle ones go first, then the unfinished request of whoever has the most, for memory whoever holds the most for the longest.
  While places are short, each answer is also the last one on its connection.
- **What an attacker can still do:** hold each place for a second for nothing, and after that for 4 KiB a second. So with 16 MB a second, or with some 500 new connections a second, he can keep others out of a server with 4,000 places.

## Threads and loops

`serve` runs `loops` event loops: the caller's thread is one, and the others are started and joined. They share one listener and one number of places. With more than one, Linux wakes one of them for a new client (`EPOLLEXCLUSIVE`), and nobody evens out
how many each has. If one can't start, for want of descriptors for example, all stop and `serve` gives the error.

A turn of a loop (`turn_until_stopped` in event_loop.rt):

1. empties its **mailbox**: answers, WebSockets, requests to other servers and wakes, from any thread, and what the loops ask each other when places are short,
2. waits in `epoll_wait` for at most 512 events: for ever if there is no connection with a time limit, else until the next full second, and for 0.1 s at most while all places are taken,
3. reads the clock, once for the whole turn,
4. looks at each connection that something happened to. A connection reads up to 64 KiB and sends about 1 MiB, and then the others have their turn. After every 16 events the mailbox is emptied again, and after each event memory is looked at,
5. ends those whose time is up, by a wheel of 64 turns of a second, and if places are short says who of its own may go. That comes last, so that nobody is blamed for a loop that was late. If there were more than 512 events, somebody's bytes may still be
   unread, so places then wait for a turn with fewer, but for a second at most.

Other threads reach a loop by its mailbox alone. Whoever posts first after the loop has gone to sleep writes to its eventfd, and later ones don't, so a group of answers costs one system call. Nobody reads the eventfd: epoll tells of each write once (`EPOLLET`).

**Locks.** Each is held for a few moves of memory, and never while a handler, a source or a callback runs: a mailbox's, a pipe's (a body that comes in, `Pipe` in body.rt), that of `Stop`, of a `Client`'s own loop, the list
of loops that run, and what the loops have said in a round about places (`Places` in places.rt). `Stop::stop` posts to the mailboxes under its lock. Otherwise nobody takes a second one. A connection itself has no lock, since only its loop has it.

**Slots.** epoll, the wheel, the mailbox and every `Reply` name a connection by its slot and that slot's generation. The generation goes up when the connection closes, so an answer that comes too late reaches nobody. If that were wrong,
one client would get another's answer. The test `late_answers_reach_nobody_else` is for this, and the fuzzer checks for each request, byte by byte, that it got its own answer.

**`Client` runs on the same loops.** A request to another server that a handler makes stays on the handler's loop, and one from another thread goes to the first that runs. Where none runs, the client starts a loop of its own, with a thread that stays.

## A connection's stages

With a client of ours (`Stage` in connection.rt):

| Stage | What it waits for | How long | Then |
|---|---|---|---|
| Head | a request | the first: 60 s from the start. Later ones: 300 s | it closes, without a word if nothing has come |
| Head, begun | the rest of it | 60 s from its first byte | 408 |
| Body | a body that is gathered before the handler sees it | 300 s without a byte, and in all 300 s and a second for each 16 KiB | 408 |
| Handling | the handler's answer | **no limit here**: the handler has to have its own | |
| Handling, with a body that streams in | the client's next bytes, but not while the handler is behind | as Body | it closes, and the handler's body fails |
| Answering | the client takes the answer | as Body, for what it takes. The time in which the source has nothing doesn't count | the connection closes before the answer is whole. If neither a length nor chunks would show that, as in HTTP/1.0, it closes with a reset, once the client has all that was sent before |
| WebSocket | whatever the source sends | a ping after 45 s of silence or up to 9 s sooner, so that those of one loop go out together, over after 90 s without a word. 30 s if something waits and the client takes nothing | closes with 1008, or what the source says |
| Lingering | the client's close, after our last word | 5 s after whatever still comes, and 30 s in all. After `Admit::Refuse` it is 300 s in all and a second for each 16 KiB that the body announced, if that is no more than would have been taken | it closes |
| Lingering, before a reset | the client's kernel to have what was sent before | 30 s in all, however slowly it takes it. While places are short it has to take 4 KiB a second | the reset |

With another server, or the proxy in front of it: Connecting (5 s), Idle (50 s, 256 of them for each loop), Waiting for the head of the response (30 s, or what the caller says) and Receiving (30 s without a byte; if it is gathered also a second for
each 16 KiB in all). `whole_ms` limits all of it, if the caller sets it.

A request goes Head, Body, Handling, Answering, and back to Head if the connection lives on. Six places need a second look:

- **A body may turn out to be longer than what is gathered.** With `Admit::Either` the handler then gets it as one that streams in, and what was gathered is the first that it reads. So whoever has many short bodies and now and then a very long one has the short ones in one piece, though a body in chunks doesn't say
  beforehand which it is. One that says that it is longer streams from its first byte. The piece with which it becomes too long goes along, and the connection reads on once all of that has been taken (`spill` in serving.rt).
- **A handler may leave a body unread for a while**, until it has room for it. The connection reads 256 KiB ahead and no more, and has no time limit then. `Incoming::line` lets the handler hear at once if the body is cut short, without a thread that reads. A reset always is, and an end if it isn't behind more than those 256 KiB. **A client that has sent
  more and then just closes looks the same as one that waits**: its kernel keeps what we don't take, and sends its end after that.
- **An answer may come before the request's body has.** Up to 256 KiB of it are then read and thrown away, for the sake of the next request. If more is to come, or nobody can know how much, the answer says `Connection: close`. Many clients
  look for it only when they have sent all, so after `Admit::Refuse` a body that says how long it is has as much time as a wanted one, by what it says and not by what comes. When places are short it goes first all the same, since `standing` asks only since when it lingers.
- **After the last answer we say that we are done, and wait for the client.** Closing at once would be a reset if the client is still sending, and the client could lose the answer that it hasn't read yet.
- **While an answer goes out nothing is read but one look ahead**, 64 KiB at most. A client that sends on meanwhile fills what Linux has for it. If that comes in pieces of some hundred bytes, Linux has no room before it has all that it had asked for. Then it
  throws away what else comes, and with it the word that the client has taken something. Both kernels only repeat themselves from then on, and after 300 s without a byte the connection was reset. The fuzzer saw it first, then cost.py with nothing but small requests in
  a row (3 of 25 runs). Of 60 clients with a small buffer that send 1 MB behind their request, 47 to 60 got stuck.

  So an answer that waits for its client is looked at once a second if there is something that we haven't read (`read_ahead` in event_loop.rt). If our kernel has no room and has heard nothing for a second, though it waits for the client's word (`tcp_info` in sys.rt), we read until
  there is room again, but no more once the inbox holds more than 256 KiB. That is for the next request, and pays for a place as every byte does. It also counts in both accounts of "Whose memory". Thousands may be looked at in the same second, so the limit is asked after
  each of them. A client that only pauses is heard, so it's left alone.
  - *Beyond those 256 KiB it stays as it was*, and the connection is reset in the end. None of the 2,112 clients that sent 1 MB with usual buffers came to that. The first version threw away what was too much and closed after the answer. But a path that loses packets looks the same for a while: with half of
    them lost, 4 of 300 clients lost a second request that they get an answer to otherwise.
  - *Not covered:* a body that streams to its handler while the answer already goes out. If the handler is behind with it we don't read either, and the same could happen. Nobody has seen that.
- **A client that closes only its sending side still gets its answer.** We can't tell it from one that has left, so a handler whose client is gone works to its end.

`Stop` refuses new connections, lets requests that have begun end, closes idle ones and tells WebSockets 1001. What is left after `grace_ms` is cut. **No loop ends before all of them have heard of the stop and none has a connection left**: until then one may still accept a client and hand it to another. And what a handler's thread fetches goes over the first loop, whoever has asked for it, and that one used to end at once if it had no client itself. Then a sign-up that waited for the PLC directory got a 500 at a stop.

## Whose memory

What a connection holds counts in two accounts: its loop's and its client's. `memory` is for all loops together, 512 MiB unless it is set, and the server sets 1 GiB if it has more than one. Each loop has an even part of it for sure, and may have what the others leave (`Places::room`). `client_memory` is what a client may have in each loop, 64 MiB while the others hold little. It shrinks with the room, so once all is taken a client has that much on all loops together. `Connection::memory` is the sum of

- what came and couldn't be used yet, and a body that is gathered: by the capacity of the buffer and not by what is in it,
- a body that streams in and that nobody has taken yet. At 256 KiB we stop reading, and go on at 64 KiB,
- what waits to go out. A buffer that many connections share, such as an event of the firehose, counts for each with its part. Files count nothing, since Linux sends them from its cache. A source is asked for more only when less
  than 64 KiB wait,
- what the source itself says that it holds for this reader (`Source::held`),
- what Linux keeps for this connection: 256 KiB of what goes out while the other side takes nothing or a reset waits for it, and as much of a body that streams in while we take nothing,
- the request's head. Once a handler has the request, head and body count until its answer, **also if the client has left by then**.

What is on its way from another server to a client counts for that client. Answers that wait in the mailbox count for the loop, as no connection has them yet.

**Who the client is.** Without a proxy it is the address that connects. With `client_header` it is the address in that header, which has to be there once and with one address, else all such requests are one client. An IPv6
client is the first 64 bits of its address, and an IPv4 address that is written as IPv6 is that IPv4 address. Behind a proxy a connection has a client only while there is a request, since the proxy uses it for many.

**When a loop has too much**, connections are ended until an eighth is free: first those that we wait for and that don't keep up 4 KiB a second, as when places run out, and then the others. In both groups the ones that hold the most for the longest go
first (`Connection::cost`: the memory times how slow the other side is). One that is ended gets a 503 if no answer has begun,
a WebSocket its last message and a close, and all others a reset. If that isn't enough, since the memory is with handlers, a request with a body of more than 64 KiB or of unknown length gets a 503, and with an eighth more every request does.
**When a client has too much**, the same happens to its connections alone, but for the last one, and it gets a 429 for large bodies.

**What isn't counted:**

- the connection itself and its places in the tables, about 0.4 KiB for each (measured with 20,000 idle ones), and what Linux takes for a socket,
- what Linux holds for an answer that it has taken from us whole and that the client doesn't read: 256 KiB at most for each connection. With 5,000 of them that is 1.2 GiB beside `memory`,
- what Linux holds of the next requests while an answer goes out: 256 KiB at most for each connection, too,
- what a handler, a source or a callback has beyond what it says,

**What this comes to if all send on behind an answer that is stuck** (attack/ahead.py: 4,950 clients, 5,000 places, two loops, 1,074 MB of `memory` in all). The process held 430 to 708 MB at most in five runs, and 87 to 147 in four without `read_ahead`. With what Linux had for its sockets it was 1,829 to 2,051 MB
in the worst round of three of these, and 1,808 to 1,858 without. It's hardly more since whoever holds more loses his place sooner: 1,777 and 1,235 of these clients were left in two runs that I looked at, and some 3,500 without. If all are one visitor it was 60 MB, and 220 with Linux's part.
Somebody else was served all the while, within a second.

**Counted, but never taken back:** what comes from another server and is put together for whoever asked (`ClientLimits::gather`, `Body::gather`). Such a connection isn't ended for room, so whoever asks has to limit how many there are.

## Every limit, and what a client sees

"Set" says who can change it: *options* are `ServerOptions`, and of those the program diamondback sets only `loops`, `connections`, `client_connections`, `client_header` and `grace_ms`. *Fixed* needs another build.

| What | How much | Set | What the client sees |
|---|---|---|---|
| Bytes of a head; its fields | 20 KiB; 1,000 | options | 431, and the connection closes |
| A head that isn't one: its line, a field, `Host`, a length | | | 400, closes |
| HTTP's version | 1.0 and 1.1 | fixed | 505, closes |
| `Transfer-Encoding` | `chunked` alone | fixed | 501, closes |
| `Expect` | `100-continue` alone | fixed | 417, closes |
| Digits of a length; of a chunk's size | 15; 8 | fixed | 400, closes. In a body that streams the handler's body fails, and the handler answers |
| Bytes around the data of chunks (extensions, trailers) | 8 KiB in one place | fixed | the same |
| Parameters of a query | 1,000 | fixed | nothing: the others aren't there for the handler |
| A gathered body | what the handler says for this request | handler | the handler's `too_large`, a 413. Closes if more than 256 KiB are still to come |
| A body that nobody wants | 256 KiB are read past | fixed | the answer says `Connection: close`, or the connection ends after it |
| What is read behind a request while its answer goes out | 64 KiB. If Linux shuts the client out, more until the inbox takes more than 256 KiB. The last read may double that | fixed | nothing. The rest waits |
| A frame of a WebSocket; a ping | 2^63 - 1 bytes; 125 | fixed | close 1002. What a client sends in messages is thrown away unread |
| Pongs | none while 64 KiB wait for the client | fixed | no pong |
| Time for a head, between requests, without a byte | 60 s, 300 s, 300 s | options | see the stages |
| Bytes a second, whether or not places are short | 16 KiB, after the first 300 s | options | 408 for a request, a cut answer |
| Connections, or behind a proxy requests under way, of one client in one loop | 1,000 (deploy: 40 for each of 2 loops) | `DIAMONDBACK_CLIENT_CONNECTIONS` | 429 for the request, which keeps the connection. Without a proxy the connection closes at once |
| Connections of all loops together | 50,000, or what the descriptors allow, two for each and 256 | `DIAMONDBACK_CONNECTIONS` | see below |
| While places are short: time between requests; for the close after the last answer; before a request or an answer has to keep a pace | 1 s; 0.3 s; 1 s | fixed | see below |
| And that pace | 4 KiB a second, paid 16 s ahead at most | options; the 16 s are fixed | see below |
| Connections that Linux keeps until we take them | 4,096, or less if the machine says so | fixed | it waits |
| Memory of a client; of a loop | 64 MiB; 512 MiB | options | 429 or 503; see above |
| What Linux keeps for a connection | 128 KiB each way, of which it makes 256 | options | a long body over a long way goes no faster than this for each round trip |
| Of another server: a head, with all that come before it; its fields | 64 KiB; 1,000 | fixed | the caller gets `Malformed` |

## When the places run out

Without a limit of its own this server would run out of descriptors, and then nobody gets in. With one, whoever takes all places keeps everybody out, and half a request is enough for each. So one place in 16 is kept free by ending
connections, in this order (`Kind` in places.rt, `standing` in event_loop.rt):

1. those between two requests, the longest first, but only after a second,
2. those that have had their last answer and only wait for the client's close, after 0.3 s. By then the answer has reached most clients. One that still sends may see a reset instead of it. After them go requests that have their answer already and only
   bring the rest of a body that nobody wants, if they are slower than (3) allows,
   One that waits for a reset stays as long as its client takes 4 KiB a second of what was sent before, as in (4),
3. **unfinished requests that don't keep up 4 KiB a second**: half a head, or a body that is still coming, also if a handler has it as a stream already. First of whoever has the most places in all loops together, and of that client's the
   one that has brought the fewest bytes a second since it began. It gets a 503, and the connection closes,
4. answers that a client takes so slowly, in the same order. They are cut.

**While places are short each answer is the last one on its connection** (`start_answer` in serving.rt). It says `Connection: close`, and is as whole as any other. Otherwise whoever sends a whole small request each 0.7 s is never idle for a second, so he
would keep a place for next to nothing: 4,400 such clients held 4,000 places with 0.33 MB a second, and nobody else got an answer.

- *Behind a proxy* a connection is shared by many visitors, one after another, and this ends it for all of them. cloudflared then opens a new one for each request, through the relay, until places are free again. That cost 0.05 to 0.1 ms for each on
  loopback. Nobody gets a cut answer or an error by it: the answer that says so is sent whole, and Go's net/http, by which cloudflared and our stand-in ask us, sends nothing more on such a connection. All 3,866 honest requests of the four runs below got
  their 200 that way. With the real cloudflared (2026.12.0) in front of 400 places, 385 of them taken, there were 5,584 answers, all 200, in 1.9 ms in the median and 1.2 without this rule.
- *A client that has sent its next request already*, before it had the answer to this one, has to send it again on a new connection, as HTTP says. We throw it away unread.
- *A client that is refused before its body has come* has 0.3 s for the rest, also of a short one, which we would read past at other times. If it looks for the answer only when it has sent all, it sees a broken connection first.

Never: a request that waits for its handler, an answer that waits for its source, WebSockets, and whoever keeps up 4 KiB a second, however many places one client has with that. So these have to be limited by whoever has them, and by `client_connections`.
crates/server lets in 1,024 readers of the firehose, and about 1,160 requests wait in its queues; requests that wait for another server have no number of their own. If such connections ever took all places, new clients would wait in Linux's queue.

**What counts as 4 KiB a second** (`pay` and `is_behind` in connection.rt). A request or an answer has its place for a second from its first byte. Each 4 KiB pay for one more second, at most 16 seconds ahead, and what wasn't paid is forgotten. So
the last seconds count and not the whole time, and one byte a second holds nothing.

- *A request* pays when its bytes come. That is an addition for each read.
- *An answer* pays with what the client's kernel has acknowledged, also of earlier answers on the same connection, since it can't get there before them. What ours has taken says nothing: that is the first 256 KiB of any answer, whether or not anybody reads them. Linux is asked for it only when places or memory are short, and
  only for a connection that hasn't paid.
- *Time in which nothing could move because of us* doesn't count: while the handler is behind with a body, or an answer's source has nothing. And if something came while we didn't read, the client has as much time again, two
  minutes at most. Linux may have thrown some of it away, and the client's kernel then tries again only after about as long (seen by the fuzzer: 6.6 s after 7).

**All loops share the places**, so nobody has to go while the server has some, however Linux spreads the clients. When a loop notices that they are short it asks the others, by their mailboxes, who of theirs may go. Each says so at the end of its turn,
and the last one picks among all of them and tells the loops. Each loop then looks again before it ends anybody, since bytes may have come meanwhile. There is one such round in 0.1 s at most. A loop that is busy for longer is left out of it, so nobody
of its own has to go and the others don't wait. A loop that has nobody to end so gets its place from another, and the next client goes to whichever loop had the connection that closed.

The same is done when `accept` finds no descriptors, though there should be places. And memory goes by the same measure: whoever is behind it goes before all others (see "Whose memory").

**What a client on a bad line can lose by this.** Nothing if it has 4 KiB a second, 33 kbit/s, and if none of its pauses is longer than what it has paid ahead: after 64 KiB in the last moment it may stand still for 16 seconds. Below that it can
lose its place, but only while places are short, and only after all clients that have more of them. An upload then sees a 503 that says so and can be sent again: the handler never had it, unless it takes bodies as streams.
Somebody who reads an answer at his own pace, and not at that of his line, needs more than 4 KiB a second, about 10 KB: his kernel says that it has room again only when a good part of its buffer is free, and may be silent for longer than 16 seconds before.
Over loopback 8 KB a second got through and 5 didn't. With segments of 1,400 bytes, as between two machines, one of three was cut at 5 KB a second and none at 10. The buffers of a proxy hide its clients' pace altogether.
There is an older limit that has nothing to do with places: a body or an answer may take 300 s and a second more for each 16 KiB. At 4 KiB a second that is over after 400 s and 1.6 MB, and a blob of 5 MB needs 8.3 KiB a second.

**What it costs an attacker** to hold 4,000 places for good: 16 MB a second that he sends or takes, all the time. Without paying, each place is his for a second, or for one answer, and has to be taken anew. That leaves room for others until he opens
about 500 connections each second, or 0.13 for each place, and closes none. One round ends at most as many as are to be free, 250 here, and whoever is ended keeps his place for the 0.3 s of (2). At 450 a second visitors waited for 0.00 s in the median, at
600 for 0 to 2 s in different runs, at 800 for 4 to 8 s, and at 2,000 for longer than 10 s, and some for more than a minute, in Linux's queue. If he has only a few addresses, `client_connections` ends that earlier. It doesn't cost him much, so
whoever has many addresses can still keep others out this way, only no longer with a few thousand half requests that lie still, or with a few small ones.

**What it costs us** to look for places when it finds none, measured with WebSockets in all of them: 0.25 % of a core with 5,000 connections, 0.85 % with 20,000 and 1.75 % with 50,000. Nothing while one place in 16 is free. Where answers aren't read it's one more system call for each, a microsecond at most.

**What it does.** 100 clients hold 6,000 unfinished requests at a server with 5,000 places and four loops, behind deploy's relay and a stand-in for the tunnel, for 30 s (tools/net/attack/places.py), on a machine with much else to do:

| | Honest requests with a 200 | In the median | The longest wait |
|---|---|---|---|
| Without this rule (two loops) | 0 of 3: all timed out after 30 s | | |
| With it | all of 1,656 | 2 ms | 0.7 s |
| The attackers give each request up after 6 s for a new one | all of 1,113 | 2 ms | 2.2 s |
| After 3 s | all of 839 | 2 ms | 1.1 s |
| After 1 s, which is some 5,000 new ones each second | all of 242 | 0.16 s | 2.2 s |

Each run has four uploads of 400 KB at 40 KiB a second beside these, and all of them got through. In earlier runs of the last line one request of 386 got a 502 from the stand-in, whose own queue was full.

And without a proxy, at a server with 4,000 places and four loops (shortage.py; the second and third line with 400 places):

| | The version before this one | Now |
|---|---|---|
| An upload whose handler begins to read after a minute | 503 | 200 |
| Uploads at 5, 8, 12 and 15 KB a second beside 450 half requests a second, none older than 0.9 s | 503 | 200 |
| How many places are taken when the first of twelve still uploads has to go, with 1, 2, 4 and 8 loops | 189 of 400 with two loops, 95 with four, 48 with eight | 376 with each |
| Visitors beside 300 half requests a second that nobody closes | 4 s in the median | 0.00 s, 0.1 s at most |
| Visitors beside 300 clients a second that ask for a large file and read nothing | not tried. A version of the same day had no place for anybody for 45 s and more | 0.00 s, 0.1 s at most |
| Visitors beside 4,400 clients with a whole small request each 0.7 s | half of them timed out after 30 s | 0.06 s, 0.2 s at most |

**The limit of whatever stands in front has to be higher than ours**, or it turns people away before any of this happens, and it can't know who gets on. deploy's relay did so at 4,000: with 3,980 connections in it, 36 of 36 honest requests got their 200, with 4,000 all
36 got a 502, and no log had a word of it. (Measured on an older relay; it has a higher limit and a line in the log since.) It's never high enough for everything: whoever has more connections than it takes has it turn others away.
With 6,000 attackers who renewed each after 3 s, a relay that takes 6,250 did so with 6 of 946.

## Which proxy hides what

In deploy a request comes through Cloudflare, cloudflared, a door, a unix socket, a relay, and then to us on loopback. The door and the relay pass bytes on as they are. docs/PUBLIC.md has what was seen of Cloudflare, and where from.

| | Through Cloudflare's quick tunnel | Behind nginx or Caddy | Nobody in front |
|---|---|---|---|
| Half a head | can't reach us: whoever passes a request on needs its head first | the same | reaches us |
| A body that comes slowly or not at all | **hidden**: the request reaches us when its body is whole. Seen once, with one request of one size, and none of Cloudflare's pages promises it. A named tunnel hasn't been tried | nginx hides it unless `proxy_request_buffering` is off. Caddy passes it on as it comes, unless `request_buffers` is set | reaches us |
| Heads that two readers could take differently | written anew: cloudflared reads a request from Cloudflare and sends it with Go's net/http | the proxy's own reading decides | reaches us |
| An answer that a client takes slowly | Cloudflare took 40 MB off us at once for eight such clients. Its pages don't say how much it takes, so we have to bear it alone | nginx hides it up to 1 GiB (`proxy_max_temp_file_size`) unless `proxy_buffering` is off. Caddy doesn't | reaches us |
| WebSockets that are slow or silent | reach us | reach us | reach us |
| Whose a connection is | cloudflared's, which sends requests of many clients over it, one after another. `CF-Connecting-IP` says whose each is | the proxy's | the client's |
| A connection that we close as idle | a request may be on its way on it. cloudflared doesn't try again, and its client gets a 502. When places run short that can happen to those that are idle at that moment. After that there are none, since each answer says that it is the last | not tried | the client's to deal with |

What is said of nginx and Caddy is from their documentation, and nothing here was ever run behind either.

So through the tunnel the slow uploads of "When the places run out" don't come. The rule is there since nothing of Cloudflare's promises that, and for whoever runs this behind something else. The tests and attacks here all go to the server itself, or
through a stand-in that hides nothing.

`client_header` must be set behind a proxy, and must not be without one, or a client says itself who it is.

## What is proved, and what isn't

**Proved, in http_wire** (docs/STATUS.md says how that was run, and what it rests on): that a head has one reading, that a body ends where RFC 9112 says however the network cuts it, so that no byte of one request is taken for a part of another, and that frames
are read as RFC 6455 says. Those are statements about functions that get bytes and give positions.

**Not proved: that this crate gives them the right bytes.** Five things have to be so here, and each is a few lines:

| What | Where |
|---|---|
| The bytes of a connection are shown in the order in which they came, each once: what couldn't be used yet first, then what came since. `http_wire`'s `Inbox` keeps them and is proved; when it's asked is up to this crate | `receive`, `use_input`, `use_inbox` |
| A body goes on where `part` stopped, also if it stopped since nobody has room for more | `use_bytes`, `take_parts` |
| A body is read right behind its head, by what that head says of it, also if the request is refused before its body was read | `start_request`, `admit`, `answer_early` |
| Each piece is passed on once and in order | `take_parts`, `Pipe::push` |
| What is behind a body's end is the next request, and nothing more is read from a connection whose head or body was refused | `end_request_body`, `break_body`, `refuse` |

Of 28 bugs planted in these (tools/tree-specs/planted/http.py) the tests notice all 28. Four of them got past the tests at first, which says what such a number is worth.

Also only tested: that an answer goes to who asked, that memory and places have their limits, every time limit, the client, and the order in which pieces of an answer go out (`Output`). Five mistakes in how a body that turns out to be long is handed on are all noticed. Of 61 others planted in
how places are given and taken and in what is read behind a request (tools/net/planted.py) the tests noticed 60 in the last run. The other one has the server read ahead for whoever is silent, though Linux still has room. Then more is read than needed, under the same limits; tests noticed it in two runs of
three, by chance. Seven got past them at first, and one of those only in two runs of eight, since it depended on who had connected a few milliseconds earlier. Two more aren't in the list, as no test can see them, and planted.py says which.

What memory safety rests on besides: `unsafe` stands twice in this crate, both in sys.rt, where a number that Linux has just returned becomes an owned descriptor. The system calls are the standard library's, and what each `requires` isn't checked when it runs
(docs/MEMORY-SAFETY.md).

## How it was tested

| What | Where | How to run it |
|---|---|---|
| 80 tests of the server and the client over loopback, those of memory with the process's own | tools/net/tests/server.rs | tools/net/build.sh, then rustc |
| Reading, writing, and each contract of http_wire on values | tools/net/tests/wire.rs, tools/net/contracts | the same |
| Each bug that was found by reading, thousands of slow and idle clients, and what happens when descriptors run out | tools/net/attack/{probes,limits,starved}.rs | probes.sh, 7 minutes |
| Every number, name and list at its limit, just above and far above | edges.py | boxed.sh |
| Many clients that send good, broken, cut and pipelined traffic and check each answer byte by byte, with an upstream that does the same | fuzz.rs | |
| The same conversations with this server and Node's or Go's | differ, mirror.rs, tools/net/check | |
| The whole server on the AppView's bad day, with thousands who read nothing, and against its older self | badday.py, unread.py, twins.py, beside.py | boxed.sh |
| Thousands of unfinished requests that take all places, through deploy's relay | places.py | |
| Who loses a place when they are short: late handlers, slow lines, 1 to 8 loops, answers that nobody reads, small requests again and again | shortage.py | |
| What all hold together if every answer is stuck and its client sends on | ahead.py | |

**None of these uses the machine's own loopback.** Linux remembers each connection of the whole machine for up to two minutes, also those on 127.0.0.1, and beyond 262,144 nobody on it gets a new one. The 80 tests open some 12,000, and shortage.py's `small` 220,000.
Once it filled that, and other programs on the machine could look up no name for three minutes. So the tests, the fuzzer, shortage.py, places.py and the Go programs that bring their own server start themselves again on a loopback of their own (attack/alone.rs and
alone.py, with bwrap). What needs boxed.sh, and tools/net/check, whose server somebody else starts, refuses to start outside one. wire.rs opens no connections, and cost.py one for each measurement.

**What the random tools don't find.** They make lengths by hand and spoil a few bytes, so a number far above its limit comes only if somebody has thought of it. Two planted bugs showed it: without the limit on a length's digits the server
stopped with an overflow, and no tool noticed, as none sent more than 14 digits but by a rare accident. **So clean runs of those tools say nothing about longer ones**, nor about 256 fields of one name, where a counter of 8 bits would be back at 0.
`edges.py` is for these: for each number, name and list that a parser takes it sends one at the limit, one above and one far above, whole and in pieces, and a second request that shows where the first ended. What has to come back was written down by
hand, before any run. 28 answers of the first run differed. Both times what was expected was wrong and the code's own comment right, so two rows were corrected after looking. What it doesn't send at its limits: `connections`, `client_connections` and `memory`, which
limits.rs and the server's tests have, and each time limit, of which limits.rs has some.

## What it refuses on purpose

Others take these, but two readers could disagree on where the message ends: a length together with chunks, a length given twice even if equal, folded lines, and spaces after a chunk's size.

**`GET http://host/path` gets a 400**, though RFC 9112 (3.2.2) asks a server to take it. It would name a second host beside `Host`, and `http_wire`'s grammar, in which each request has one reading, has no place for it. No proxy in front of us sends it.

`CONNECT /a` is an ordinary request, and a target may have bytes from 0x80 on.

## What it doesn't do well

- **Whoever opens connections fast enough keeps others out**: about 0.15 a second for each place, from enough addresses. "When the places run out" has the numbers.
- **An `accept` that fails for one client's network error rests the listener for up to a second.** New clients wait for so long. Read, and never seen: on Linux such errors come with the next `accept`, and TCP hardly has any.
- **At a stop, and when places are short, a connection that is idle for us but has a request on its way is cut.** Its client can't know whether the request was handled. HTTP/1.1 has no way to say so before.
- **Each `Client` that is used where no loop runs keeps a thread** for as long as the process runs. The server makes one.
- **A handler has no time limit here**, and a client that has left isn't noticed while a handler works.
- **A client's limits and memory are each loop's own**, and Linux gives nearly all clients to one loop while that one is quick. With two loops a client may have twice as much, and one loop may be out of memory while the other isn't. Places are for all loops together.
- A list of names in `Connection` costs up to 0.6 ms for 14 KB of them, 40 times a plain request.
