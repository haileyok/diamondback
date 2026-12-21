# gzip: what it is made of, and why

Answers go out through `Compressor`, and encoded bodies of requests come in through `gunzip` and `inflate`. `inflate_raw` is
for the entries of ZIP files, when an upload's type is guessed. All figures here are from **rustc**.
The crate isn't proved: the contracts are written, and the theorems about the formats are checked by antt, but `proofs/`
doesn't exist.

## Depend on the example, or copy it?

Both. Rattle's `examples/zlib` (Apache 2.0) is taken in two ways:

| | From the example | Why |
|---|---|---|
| Depends on it | `inflate`, `format`, `common`, `bytes`, `lemmas`, and `checksum` of `third_party/adler2` | The decoder writes into a slice, so its limit is the slice's length, and it needs nothing else from us. Its proofs stay valid as they are |
| Copied and changed | `blocks`, and of `deflate` the search with one table | `deflate(bytes, level, out)` allocates and zeroes its tables in each call and always makes new Huffman codes |

The fixed cost of the example's level 1 was about 3.2 us a call. Without CRCs, answers of 1 KB took it 4.2 to 5.7 us per KB, and
ours 1.5 to 1.7. At 70 KB it was 2.1 against 1.5 (load 48). That can't be had from outside, since the memory has to come from
the caller. Most answers of a PDS have 1 to 8 KB, so it pays for the copy.

What it costs: the names `bytes`, `common`, `format`, `lemmas`, `inflate` and `checksum` are taken in our program, as crates go
by their Bazel names alone.

Each copied file keeps its header and says what was changed. LICENSE and NOTICE are for all of them.

| File | Compared with the example |
|---|---|
| `lengths.rt` | unchanged |
| `codes.rt`, `header.rt` | only asserts, see below |
| `spelling.rt` | without the kernel for AVX-512 |
| `sink.rt` | appends to a `Vec`, through a buffer of 16 KB that the caller keeps |
| `tokens.rt` | `count` is new: symbols are counted once per block, not while searching |
| `block.rt` | a block below 16 KB first tries the ready code |
| `blocks.rt` | borrows its memory, and ends a block only when 16,384 tokens are there |
| `search.rt` | keeps the table between answers; the length decides on the hash; no passes |
| `ready.rt`, `crc32.rt`, `frame.rt`, `why.rt`, `bodies.rt`, `lib.rt` | new |

Where a file calls a function of the example's crates that has a `requires`, an `assert!` before the call says the same, since nothing else checks it at run
time. While gzip isn't proved, that keeps a wrong length from becoming a read or a write outside of the buffer.

Left out: levels above 1, the passes and kernels for AVX-512 (off in our build anyway), cuts, and smoothing after zopfli.

### What is left of its theorems

- **Decoding: all of them.** `inflate`'s contract says that its output is what `format`'s specification decodes, that `TooSmall`
  means the content is longer than the room, and `Invalid` that there is none. Our contracts are about the frame around it.
- **Encoding: the outline.** The contracts of the unchanged files are as they were, so `Codes`, `Header`, `Spelling` and their
  laws should carry over once names are changed (about 900 lines of proofs). `Sink`, `Block`, `Blocks` and `Tokens` need changes, since
  a stream now starts somewhere in a `Vec` (about 1,500 lines to go through). The search needs new proofs, with those of
  `HashPass` as a pattern. `ready.rt` needs the theorem that its lengths make a whole code, which is a computation.
- Nobody has tried any of this. It needs the compiler, as contracts become goals only there.

## Whatever the tables hold

One `Compressor` serves the answers of many users, one after the other. What must not happen is that something from one gets
into another. Three things see to that:

1. A table entry is a number, a place where the same bytes might be. `match_len` compares the bytes at that place **of this
   input** with those at hand, after a check that the place is before them, in this input and within 32,768 bytes. No entry can
   make a match that isn't one.
2. The other buffers (tokens, output, codes) are written before they are read.
3. `base` grows by the answer's length and 32,768 with each answer, so entries of earlier ones are out of reach. An answer comes
   out as from a new `Compressor`. After 4 GB of content `base` wraps round. A very old entry can then look like a near one, and 1. holds.

In the specs: `Compressor::gzip` promises for **any** state of `self` that it appends a member of these bytes (it has no
`requires`, and only the lengths of the tables are an invariant), and `gunzip_gzip` in `specs/Members.antt` says that such a
member decodes to exactly these bytes. The first is a contract that isn't proved, the second is a theorem.

In the tests: `any_tables` compresses with tables full of random numbers, of places near the current one, and of those that
other answers left with the same `base`, and decodes all of it. `same_after_others` compares with new tables. zlib, node, Go
and klauspost/compress decode what is written. Five of the mutants break point 1 or 3, and all are caught.

The length of an answer still says something about its content (BREACH). Whoever calls this crate has to see to that.

## How it writes

- One greedy search with a table of 16,384 places, on 5 bytes (6 or 7 for long answers). zlib's level 6, which is the reference's,
  makes answers 9 to 15% smaller at 1 and 4 KB and at most 4% smaller from 16 KB on, and takes 5 to 22 times as long.
- **The ready code.** A block below 16 KB is first written with a code made once from typical answers (`tools/gzip/train.py`).
  It stays if it saves an eighth at least. Otherwise the block gets its own code, the fixed one, or none, whichever is shortest.
- **CRC-32** folds 32 bytes at a time with a sparse multiple of the polynomial, without a carryless multiplication (we found none in
  Rattle's library): 0.06 us per KB at 64 KB, about 0.3 times zlib's.
- `part` compresses each part alone and ends it with a whole byte, so that a client can decode all that has arrived.

### Speed

CPU time per answer with its CRC, from `tools/gzip/speed.sh` at a load of 150 to 185 on 48 CPUs: the mean over 40 different answers, for each the
least of 150 rounds. Ours is Rust from rustc with bounds checks, for x86-64-v3. cocoon's is klauspost/compress 1.19.2 at `BestSpeed` with a pooled
writer, as its server/compress.go has it, without Go's collector. zlib is 1.3 at level 6. "Cold" walks over 8 MB before each answer, as a server's other
work might.

| Answer | Bytes | Ours, us | us/KB | cocoon, us | zlib 6, us | Ours cold, us | cocoon cold, us | Ours is longer than cocoon's by |
|---|---|---|---|---|---|---|---|---|
| likes, 1 KB | 1,196 | 2.3 | 1.96 | 9.5 | 50 | 3.1 | 13.0 | 16% |
| posts, 1 KB | 1,521 | 2.5 | 1.71 | 19.5 | 25 | 3.9 | 20.5 | 9% |
| likes, 4 KB | 4,284 | 6.4 | 1.53 | 21.3 | 71 | 8.4 | 21.8 | 10% |
| posts, 4 KB | 4,763 | 8.7 | 1.86 | 33.4 | 57 | 9.4 | 33.4 | 5% |
| likes, 16 KB | 16,636 | 32.0 | 1.97 | 54.1 | 191 | 34.4 | 52.5 | 0% |
| posts, 16 KB | 17,491 | 32.9 | 1.92 | 75.1 | 167 | 37.9 | 75.1 | -1% |
| likes, 64 KB | 65,658 | 93.6 | 1.46 | 197.9 | 797 | 108.4 | 178.5 | -1% |
| posts, 64 KB | 67,986 | 128.1 | 1.93 | 258.9 | 944 | 108.1 | 232.4 | -1% |

So 4 to 8 times cocoon's speed at 1 KB, 3 to 4 at 4 KB, and 1.7 to 2.3 at 16 and 64 KB. What the Rattle compiler makes of the same source
wasn't measured. 16 KB cost us more per KB than 4 KB since a block from 16,384 bytes on always gets a code of its own.

## How it reads

The rules are node's zlib as the reference uses it, found with 4,560 bodies through node and its `raw-body`:

- Several members make one body. A zero byte after a member ends it, and what follows is ignored. Anything else has to be a
  member. After a zlib stream everything is ignored.
- A wrong header, CRC or length, or an input that ends early gives `Invalid` with zlib's words. `inflate` only says that a stream
  is wrong, so `why.rt` then reads it again, one bit at a time, to find out what zlib would say.
- The limit is checked while decoding. Node hands its output on in parts of 16 KB, and the reference adds these up, so a
  damaged body is `TooLarge` rather than `Invalid` if the damage comes after the part that passes the limit. So does ours.
- Memory: room for as much as the body probably has, and at most for the limit and 16 KB. If that was too little it starts again with all.

Our own rules:

| | Here |
|---|---|
| Members | 64, and one more for each KB of the body; then `Invalid("too many members")`. Each costs `inflate` new tables, 3.3 us, so 1 MB of empty ones took 172 ms |
| brotli, zstd | neither is read. 415 (the caller's) |
| Damaged body of uploadBlob | 400 (the caller's): the mistake is the client's |
| Body that arrives in pieces | as if it had arrived at once, also where it is both damaged and too large |

### What bodies can cost

The worst bodies that we found, with a limit of 4 MB, in ms of CPU time (least of 9), and node 24 beside it, at a load of 195:

| Body | Bytes | Here | Node |
|---|---|---|---|
| Bomb of 100 MB | 97,221 | 0.2 | 8.0 |
| JSON | 692,376 | 2.5 | 6.7 |
| Dynamic blocks without content | 1,048,520 | 47 | 67 |
| The same, without an end | 1,048,518 | 129 | 66 |
| Fixed blocks without content | 1,048,590 | 21 | 12 |
| The same, without an end | 1,048,588 | 38 | 12 |
| Literals | 789,489 | 3.3 | 3.1 |
| The same, cut off | 789,480 | 18 | 3.1 |
| Empty members (refused) | 1,048,560 | 4.7 | 4.1 |

So a damaged body can cost up to 0.12 us per byte, twice what it can cost in node. The second reading in `why.rt` is more than half of that. If it
ever matters, `Invalid` could go without zlib's words. `compressed_bound` says how long an encoded body may be, and
the server should check that before it reads one.

### Brotli

What a decoder would take (RFC 7932): the static dictionary of 122,784 bytes with its 121 transforms, prefix codes in two forms,
block types for literals, commands and distances, context maps for literals and distances, and a ring of the last 4 distances. I'd
guess 1,000 lines of Rattle beside the data and as many of specification, and more for proofs, as no example has any of
it. It is the largest parser that strangers could reach without an account, for an encoding that hardly a client sends. Not
in M1, and only if a real client needs it.

## Tests

`tools/gzip/check.sh [debug|release]` builds the crate with rustc and runs all of them. Vectors are in `vectors/gzip`, from node,
zlib (through Python) and Go, none from ours. `tools/gzip/mutants.py` breaks the crate in one place at a time and shows that
the tests notice. `tools/gzip/check-specs.py` runs antt over the specs, with the example's `format` and `lemmas`
below them, and looks up each name that a contract takes from them.

Last run: 11 tests pass in both modes; zlib, node, Go and klauspost/compress decode all 217 members; 260,226 damaged
bodies more (`MORE`, seed 99) give node's results and words; 69 of 69 mutants are caught; antt admits 124 declarations with
`--no-cache`, among them 13 vectors that are checked by computation.

## Not done

- No proofs of the contracts.
- `part` promises that a reader who has the parts before it goes on with this one. Its proof needs a lemma that isn't there: blocks
  that decode from nothing decode the same after any other output (`Parts.Adds` from `Sink.Decodes`). For answers written at once
  `Parts.at_once` has all that is needed.
- The deflate encoding for answers (the reference offers it) isn't there. Every client that takes it takes gzip.

