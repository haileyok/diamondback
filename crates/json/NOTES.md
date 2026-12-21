# JSON as the reference has it

The reference PDS is a JavaScript program. Its clients see that in the order of an object's members, in which numbers are integers, and in the
words of an error. This crate gives the same answers. Here is each case, what we do, and how it was found out.

"The reference" is `bluesky-social/atproto` at `941254a`, on node v24.22.3, and paths are in its `packages/`. Vectors are in
`vectors/data`, and each line in them is an answer that the reference, V8 or `body-parser` gave. `generators/json.mjs` and
`generators/json-gaps.mjs` ask them again. The tests are `vectors/data/tests/json.rs` and `json_gaps.rs`.
`tools/data/run-json-specs.py` puts the same vectors to the specs.

How the reference gets from a body to a record and back:

1. `body-parser` 1.20.9 decodes the body and calls `JSON.parse` (`xrpc-server/src/util.ts`). Ours: `parse_body`.
2. `jsonToLex` with `strict: true` checks it (`lex/lex-json/src/deep-transform.ts`, `special-objects.ts`). Ours: `check`, then `to_value`.
3. `encode` of `lex/lex-cbor` writes CBOR, with the package `cborg` 4.5.8.
4. For `getRecord`, `decode` reads it, and `stringifyLex` calls `JSON.stringify` (`lexicon/src/serialize.ts`). Ours: `cbor_to_json`.

## Bodies

`json-parse.tsv` has 3,218 documents, with the answers of `JSON.parse` and of `body-parser`.

- **Empty body**: `{}`. One with only spaces is refused: "Unexpected end of JSON input".
- **First character**: only `{` or `[`. Any other gives V8's "Unexpected token" message, even if the document is good JSON.
- **Byte order mark**: one at the start of the body is left out. A second one is an error, and so is one inside.
- **Invalid UTF-8**: not refused. Each longest start of a character becomes one U+FFFD, and so does each other bad byte.
- **Messages** are V8's, with its places and excerpts. U+FFFD stands for half of a surrogate pair in them.

## Keys

- **Repeated key**: it keeps its first place and gets its last value, at every level. `{"a":1,"b":2,"a":3}` is `{"a":3,"b":2}`.
- **Integer-like keys**: whole numbers below 2^32 - 1 without a zero in front come first, by number, in every object, also inside arrays.
  The others keep their order: as written in a document, and CBOR's order (shorter first) on `getRecord`. So
  `{"b":1,"aa":2,"10":1,"9":2}` comes back as `{"9":2,"10":1,"b":1,"aa":2}`. `"01"`, `"-1"` and `"4294967295"` are no such keys. This
  matters on input too, since it decides which of two errors is found first. Vectors: `json-gaps.tsv`, "integer-like keys in objects and arrays".

## Numbers

JavaScript has only `f64`. `json-strict.tsv` has 1,919 documents, each with the CBOR or the message at three depths.

- **`1.0`, `1e3`**: the integers 1 and 1000. **`-0`** is stored as 0.
- **Large integers**: up to 2^53 - 1 on both sides of 0. `9007199254740993` is refused with "Invalid number (got 9007199254740992)", as that is
  what JavaScript reads. `9007199254740990.9` reads as 9007199254740991 and is stored.
- **Fractions**: refused in a record, "Invalid number (got 1.5)". `1e400` gives "Invalid number (got Infinity)". `write` makes `null` of
  it, as `JSON.stringify` does.
- **Floats in imported CBOR**: finite floats of 64 bits are kept, and sent as JavaScript writes them: `1.5`, `1e+21`, `0` for -0.0. NaN and infinity
  are refused. `cbor::Value` has no floats, so only `cbor_to_json` takes them. Vectors: `json-cbor.tsv`.

## Texts

- **Half of a surrogate pair in a text** (`"\ud83d"`): the document keeps it, as `Json::Surrogates`. It is stored as U+FFFD. `write` gives `"\ud83d"` back.
- **Half of a pair in a key**: U+FFFD as soon as it is read, since that is what would be stored. So `{"\ud83d":1,"\ufffd":2}` is one key with the value 2,
  and no record has a key twice. Vector: `json-gaps.tsv`, "keys that are the same without halves".
- **U+FEFF at the start of a text or key**: we keep it. `{"text":"\ufeffhello"}` is stored as
  `a1647465787468efbbbf68656c6c6f`, with the CID `bafyreiexvpoxmxv3vies2xafixsqiuk2q7ccn3fo6owq4nyf5u4kwzf36u`, and sent
  as it was written: what we send has to have the CID that we send with it.
  Vectors: `json-gaps.tsv`, the names with "mark".
- **U+2028, U+2029, U+007F, `<`**: sent as they are. Escaped are only `"`, `\`, what is below U+0020, and halves of pairs.

## Links, bytes and blobs

The order is the reference's: an object with `$link` is a link or wrong, then `$bytes`, then `$type`. It comes before the depth, so a wrong link that is too
deep is a wrong link.

- **`$link`**: the only key, with a text of at most 128 bytes that is a CID of version 1, SHA-256, and dag-cbor or raw. Else "Invalid $link object".
- **CIDs in other bases**: base32 (`b`), base58 (`z`) and base36 (`k`) are taken, and `=` at the end of base32. We store the bytes, so what comes back is
  base32. No upper case, and no version 0.
- **`$bytes`**: the only key, with base64 as Node's `Buffer` reads it. Both alphabets, also mixed. Padding may be there, in part or not at all. Bits that
  are left over are ignored. A length of 4k + 1 is refused, and so is more padding than fits: "Invalid $bytes object".
- **Blob**: exactly `$type`, `mimeType` with a `/`, `ref` with a raw CID, and a whole `size` from 0. Else "Invalid blob object".
- **`$type`** otherwise: "Invalid $type property (number)" and the like, and "Empty $type property".
- **Not strict**: routes that write no records use `jsonToLex` without `strict`. A malformed one is a plain object there, a `$link` may hold any CID, and
  fractions stay. `special` gives `Wrong` with the message, and a caller that isn't strict takes that as `Plain`. The key `__proto__` is refused there
  too, which `check` and lexicon's `check_input` do here.

## Limits

- **Depth**: 256 containers below the record, so 257 in all. The reference counts from the body, and so 256 + 1 for `createRecord` and `putRecord` and 256 + 3 for
  `applyWrites` (`pds/src/api/record-input.ts`): these are what `check` takes. Blobs, links and bytes are no containers, so they may be inside the deepest
  one. "Input is too deeply nested". `json-bodies.tsv` has records from 255 to 300 deep.
- **Items**: 131,072 in one container: "Array is too long (length 131073)", "Object has too many entries".
- **Keys**: 8,192 bytes: `Object key is too long ("kkkkkkkkkk…")`. `__proto__` is refused: `Forbidden "__proto__" key`.
- **Our own**: `parse` has two limits more, for its stack and its memory. Containers may be `Limits::RECORD.depth` + 2 = 262 deep, and what is
  deeper gets the reference's words for a record that is. All containers of a document together may have 2^19 values, repeated keys too, and then
  the message is "Input has too many values". Two arrays of 70,000 pass.

## Our own rules

Here an answer isn't always the reference's, on purpose:

| | Here | Why |
|---|---|---|
| U+FEFF at the start of a text or key in stored CBOR | kept | the CID stands for it |
| Keys that are the same once U+FFFD replaces halves of pairs | one, with the last value | DAG-CBOR has no key twice |
| Integers from 2^53 to 2^63 in imported CBOR | sent with all digits | they are what the record has |
| CBOR with keys out of order, `undefined`, floats of 32 bits, or a text that isn't UTF-8 | refused | it isn't DAG-CBOR |
| A float that is halfway between the two shortest texts for it, in an error's words or an imported record | the higher one: `1695206500894668.3` for 1695206500894668.25 | that is how Rattle's core writes it. It is read as the same float |
| A document deeper than 262, or with more than 2^19 values | refused by `parse` | its stack and its memory |

The bytes for the third and fourth are in `json_gaps.rs`.
