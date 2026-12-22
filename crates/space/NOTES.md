# Spaces: what this crate does, our rules, and what its caller has to do

Permissioned spaces are atproto's proposal 0016 (github.com/bluesky-social/proposals). This crate has what they need below the server, as functions without a clock, random numbers, files
or a network. [INTERFACES.md](../../docs/INTERFACES.md) lists them. The vectors are what the reference's own code says of the same bytes: `packages/space` and `packages/star` of
bluesky-social/atproto at 941254a, and jose 5.1.3 for client attestations.

| File | What it has | By |
|---|---|---|
| `blake3.rt`, `set.rt` | the set hash of a repo's records | BLAKE3's paper, LtHash (eprint.iacr.org/2019/227) |
| `commit.rt`, `names.rt` | a repo's commit, and what spaces are called | the proposal, "Space repos" and "Addressing" |
| `kem.rt` | the secret of one request, which only a syncer and the repo's host have | RFC 9180, with the export of section 5.3 alone |
| `mac.rt` | the MAC of a commit or a record under that secret, as headers | the proposal, "Commit authenticity" |
| `fields.rt`, `signature.rt` | the headers' grammar, and signed requests | RFC 9651, RFC 9421 |
| `tokens.rt` | delegation tokens, space credentials, client attestations | the proposal, "Access control" |
| `star.rt`, `archive.rt`, `meta.rt` | archives, of a repo and of a space | dasl.ing/star.html, and the proposal, "Repo serialization" and "Space meta archive" |

## Our rules

Whatever is read here has to be right for the reference, and for these rules as well.

| Rule | Why | Answer |
|---|---|---|
| Tokens: canonical base64url, no `crit`, 16 KB, 34 containers in each other, no byte order mark, no text with half of a surrogate pair where a text counts | as for all tokens here ([token/NOTES.md](../token/NOTES.md)) | `BadJwt`, or the code of the claim |
| **A delegation token and an attestation last an hour at most**, as a credential does. We make them for a minute | they are good once, so whoever takes one remembers it for as long as it lasts | `BadJwt` "token lasts too long" |
| `iss`, `sub`, `jti`, `alg` and `cnf.kid` are texts | nothing else is a DID, a space or a name | the code for a missing one |
| A header with structured fields has 8,192 characters at most, and 64 members, 64 items in a list and 64 parameters of each | each new name is compared with all before it. Honest ones have two members | "malformed", as for a broken one |
| A header's value has no control characters but tabs | what is signed is lines, one for each value | "missing or malformed" |
| A record in an archive is canonical CBOR without floats, at most 260 containers in each other | it is what we store and send on, and as it is for `importRepo` | `InvalidSpaceRepo` "invalid record cbor at .." |
| An archive's metadata has at most 1,024 values, and 32 containers in each other | both kinds have a handful there, and nobody reads more | `InvalidStar` "invalid metadata" |
| In a space's archive a policy has at most 4,096 values, 32 containers deep, and a part of its state, or a writer, 8 values, 2 containers deep | they are held in memory, where a value takes 32 bytes, and a megabyte could have a million. The largest policy that we know has a list of apps, and the largest state three values | `InvalidSpaceMeta` "too many values at .." |
| A space's archive has its policy first, and keys in UTF-8 | the policy says what the rest is | "missing policy", "key is not UTF-8" |
| A commit's `space` has no `#fragment` | it is the name of a space | "invalid repo metadata" |

The limits of archives are the proposal's: 64 KiB of metadata, 4 KiB for a key, 1 MiB for a value.

## What the caller has to do

- **Nothing of a repo's archive counts before `End`.** Only that says that the records are the commit's. And the commit isn't signed, so look at whose it is and for which space, and if it came from another host
  then at its MAC.
- A credential: its issuer has to be the authority in its `sub` (`SpaceRef::did`), its space the one that is asked for, `check_use` has to pass for its `holder`, and the audience there has to be the DID that the request
  is about. Then see whether it was revoked, by its space and `id`.
- A delegation token: its issuer has to be a DID, its audience `host_audience` of the authority in its `sub`, and its `id` new. An attestation: its issuer a client's address, its key one of that client's with this
  `key_name`, and its `id` new. Remember issuer and id until `expires`, and only after `verify` said `Ok`, or strangers fill the memory.
- After an error of `verify` the key may just be old. Look it up afresh, once.
- `SetHash` doesn't know what is in it. Whoever adds a record twice, or removes one that isn't there, gets the hash of no set and no error.
- A new key for each `encapsulate`, also when a request is sent again.

## Secrets and time

`decapsulate` handles the account's secret key: `SecretKey::shared_x` reads all eight multiples of the point for each of the 64 digits, picks with masks, and doubles and adds the same number of times for each key.
A MAC is compared in all of its 32 bytes. That is about the text of the program, as in [curve](../curve/src/lib.rt): nothing proves it, and the compiler promises nothing. `tools/crypto/check.sh time` and `rattle-time` run `shared_x` for nine very different keys in a small program, one instruction
at a time: with both compilers all nine have the same instructions and addresses. `Shared` has no `Debug` and no `Clone`.
Tokens, requests and archives have no secrets of ours in them, and what reads them does branch on them.

## What was checked, and how

- **Under rustc:** `tools/space/check.sh` runs all 10,838 lines of `vectors/space` and some properties, with overflow and bounds checks on. Every archive is read whole, byte by byte and in pieces of other sizes. `tools/crypto/check.sh` has the shared points, at
  the edges too, as noble and OpenSSL say them. `tools/space/mutants.py` breaks the code in one place at a time and wants a test to fail.
- **With Rattle's compiler:** `tools/rattle/prove.py space --final` says that the crate is proved. What that is worth is below.

## What is proved, and what isn't

`verdict: proved crate=space functions=190 proved=69 by_trait=0 no_contract=121`. For all 190 functions: they end, they stay inside their memory, no sum overflows and none panics, for every input. `tokens.rt`'s writers are the exception in one thing: a
signature needs a nonce, and that the search for one ends is proved nowhere ([curve/DESIGN.md](../curve/DESIGN.md)).

69 of them also have a contract. [specs/Promises.antt](specs/Promises.antt) says what follows from those:

| Claim | What it says |
|---|---|
| `AnyOrder`, `RemoveUndoesAdd`, `AddUndoesRemove`, `RemovesOne`, `SumIsBoth`, `IsAHash` | the set hash depends on what is in the set, and on nothing else |
| `EndsAnArchive` | when `StarReader` says `End`, the pieces that came were an archive, and what it gave is all of it |
| `ReadsWhatIsWritten` | an archive within the limits is read as what was written, in whatever pieces it comes, and never refused. After `end` each call gives the next step, up to the last |
| `EndsTheRepo` | when `RepoReader` says `End`, the archive had exactly the records that it gave, each path once and in order, and the commit has their digest |
| `WritesAnArchive`, `CommitsAreMeta` | what `RepoWriter` writes is an archive of its records, with metadata that a reader takes |

[specs/Blake3.antt](specs/Blake3.antt), [Set.antt](specs/Set.antt), [Star.antt](specs/Star.antt) and [Archive.antt](specs/Archive.antt) have the definitions, which are to be read too. BLAKE3's is checked against seven vectors in
[Vectors.antt](specs/Vectors.antt).

**Not proved:** why `RepoReader` refuses a path, a record or a commit, so that it takes every honest archive is only tested; the reader and the writer of a space's own archive; and all that is said of tokens, MACs, the shared secret,
structured fields and signatures. A caller that pushes after `end` is outside of the claims.
