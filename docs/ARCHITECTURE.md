# Architecture

## Decisions

1. **No foreign code.** An `extern` contract is an axiom, one false axiom voids every guarantee, and no theorem covers an
   executable that links C. So: no SQLite, no libsecp256k1, no OpenSSL. Hashes, curves and storage are our own.
2. **TLS stays outside, for now.** Inbound, a reverse proxy or a tunnel has the certificate. Outbound HTTPS goes through an
   egress proxy on loopback (`conformance/egress`) that is told the target, and which also refuses private addresses.
3. **Two dialects, chosen by who checks.** Plain Rattle has *no* bounds or overflow checks at run time: an unproved build of it
   can corrupt memory. `#![dialect(Rust)]` checks at run time and panics (which aborts the process).
   - Core crates (below) are plain Rattle and are meant to be proved.
   - `http`, `oauth`, `backup`, `cipher`, `server`, `say`, `diamondback` and most of the store's shell are in the Rust dialect.
   - The server itself listens on loopback only, and `server` enforces it. What faces the internet is a build in which indices and overflow are checked at run
     time in all of our crates but `encoding`: the program with a verdict ([MEMORY-SAFETY.md](MEMORY-SAFETY.md)), or rustc's. And it runs in a sandbox: [PUBLIC.md](PUBLIC.md).
4. **Total parsers.** A panic aborts the whole server, so whatever reads bytes from the network is `#[total]`, returns
   `Option`/`Result`, and has explicit limits on depth and size.
5. **Our own store**, append-only with group commit (see below).

## Crates

Each depends only on those above it.

| Crate | What it does | What it should promise, most important first |
|---|---|---|
| `say` | lines on standard error, for whoever runs the server | never panics and never waits, whatever becomes of the log |
| `encoding` | varint, base32 (lower, no pad), base32-sortable, base58btc, base64url, hex | `decode (encode x) = Some x`; `decode` accepts only what `encode` writes |
| `hash` | SHA-256, HMAC, HKDF, PBKDF2, and SHA-1 for the WebSocket handshake and for the HMAC that YubiCloud signs with | equals a direct transcription of FIPS 180-4 |
| `cipher` | ChaCha20-Poly1305, for backups alone | tested: equals RFC 8439, by vectors that OpenSSL made |
| `cbor` | DAG-CBOR values, canonical encoder, strict decoder, CIDs | round trip; only the canonical form is accepted; total on all input |
| `syntax` | DID, handle, NSID, record key, TID, at-uri, datetime | a value of the type satisfies the grammar (type invariant); TIDs strictly increase |
| `json` | parser, writer, atproto's JSON <-> CBOR mapping (`$link`, `$bytes`, blobs) | total; depth and size bounded |
| `mst` | the Merkle search tree: insert, delete, diff, proofs | the tree is a function of the key/value map, whatever the order of edits |
| `car` | CAR v1 writer and reader | round trip |
| `curve` | secp256k1 and P-256: field and scalar arithmetic, ECDSA sign (RFC 6979, low-S) and verify, did:key | arithmetic equals that of the integers mod p; verify accepts what sign makes |
| `password` | scrypt, in the reference's stored format | equals RFC 7914 |
| `factor` | what a sign-in needs if the account has YubiKeys, and what an answer from Yubico is worth | nobody gets in by the password alone (specs/Promises.antt) |
| `token` | JWTs: HS256 sessions, ES256K/ES256 service auth | a token that verifies was signed with that key, for that audience and time |
| `space` | what permissioned spaces need below the server: set hashes and commits of repos, MACs under a shared secret, delegation tokens and credentials, signed requests, STAR archives | the set hash doesn't depend on the order; an archive that is taken as whole has exactly its commit's records |
| `gzip` | gzip for answers; gunzip and inflate with a limit for bodies | gunzip of gzip gives the bytes back, and the limit holds |
| `store` | the log-structured storage engine | recovery finds every group that was synced, whole and in order, and at most one more (`Opens` in specs/Opening.antt; crates/store/DESIGN.md, "The crash model", has what it assumes of the disk) |
| `repo` | commits: apply writes, sign, blocks and CAR slices for the firehose | a commit's root is the MST of the records after the writes |
| `http_wire` | HTTP/1.1 heads and bodies, and WebSocket frames, as functions from bytes to positions | request framing has one reading (no smuggling) |
| `http` | epoll loops, HTTP/1.1 server and client, WebSockets | tested: buffers, places and times are bounded |
| `lexicon` | lexicon schemas and record validation | total |
| `oauth` | what OAuth needs no server for: strangers' keys, nonces, DPoP proofs, what apps say of themselves, scopes in words, pushed requests under our MAC, codes and tokens, and escaped text for the page | a proof that is taken was signed with the key that it names, for that request, and not before its nonce |
| `backup` | copies the store's files, the log and the blobs to a folder or a bucket while the server runs, and makes a data folder of that | tested: what a restore gives is what a crash at that moment would have left |
| `server` | XRPC handlers, sessions, sequencer, firehose, proxying, blobs, PLC | tested by the conformance harness |
| `diamondback` | the program | |

## The store

What a profile of cocoon says, which has its data in SQLite: SQL is 43% of a create's CPU and writing pages another 28%; an
account's blocks lie one to a 4 KB page, so a cold export is hundreds of thousands of single reads; and on one core the whole
server stands still during a sync. So:

- **One append-only log** of framed, checksummed groups. A *group* is all commits that were waiting; one `fdatasync` covers it.
  A dedicated thread syncs, so the event loop goes on serving during a sync. Answers are held back until their group is durable.
- **The log is the firehose.** A repo event's sequence number is its position in the log, and its bytes hold the new blocks, so a commit has one place. (The disk gets each byte twice, as a segment is filled with zeros first.)
- **At most two files per account**, written by a housekeeper thread. The *base* has the repo: a CAR file with tables by key and by digest behind
  it. The *top* has the private rows, and what the repo has gained and lost since the base. So an export is mostly a sequential read, a
  deletion an unlink, and a backup a copy of the files that are new. One file, rewritten whole, was the first plan. Simulated at the load of
  cocoon's set it writes 155 KB a commit, and base and top write 25 KB.
- **No index of records in memory.** At 500,000 accounts it would take about 7 GB, by an estimate. Memory holds a little per account
  and an index of what is in the log but in no account's file yet, which has a limit.
- **The event loop never waits for a disk.** It reads only what is cached; a request that needs more is run again on a worker thread.
- **Recovery is the theorem**: for all groups that were synced, one that was being written, and any bytes behind the synced ones, a start returns
  the synced groups, or those and the last one. It has a hypothesis that a checksum can't prove: that a torn group doesn't pass its sum.
  What a crash can leave behind on a disk is an assumption, and is written down as one.

The details, with what was measured and what is only estimated, are in `crates/store/DESIGN.md`.

## How we know it works

1. `vectors/`: golden files made by the reference and by other implementations, never by our own code.
2. cocoon's conformance harness, which isn't public yet, with this server in slot B: every difference a client could see from the reference PDS.
3. Proofs, for the promises above. A proof about the wrong spec is worthless, so specs are short and are tested against the vectors too.
4. `tools/perf`: the same load on this server and on others, each on **one core**, with the CPU time per request.

[STATUS.md](STATUS.md) says which of the promises above are proved, and which are only tested.

## Milestones

The scripts and the other documents speak of these two. `tools/surface/methods.txt` has their methods, and `conformance/milestones/` their scenarios.

- **M1** an account can be created, sign in, write and read records; `getRepo` and the firehose verify with an independent implementation. Reached.
- **M2** conformance over the non-OAuth endpoints, with every difference explained: accounts that move, mail, identity, administration. Reached.

OAuth came after these, and then spaces. Both are whole, and off unless a setting turns them on. TLS isn't written.
