# What comes from others

The rest of this repository is under the [MIT license](LICENSE).

| From | License | What of it is here |
|---|---|---|
| [Rattle](https://github.com/anthropics/rattle), Copyright 2026 Anthropic PBC | Apache-2.0, in [crates/gzip/LICENSE](crates/gzip/LICENSE) | Parts of `crates/gzip`, from its `examples/zlib`. [crates/gzip/NOTICE](crates/gzip/NOTICE) says which, and what those are based on in turn |
| libdeflate, zlib, zstd, miniz_oxide, image-webp, zopfli | [MIT](licenses/libdeflate.txt), [Zlib](licenses/zlib.txt), [BSD-3-Clause](licenses/zstd.txt), [MIT](licenses/miniz_oxide.txt), [MIT](licenses/image-webp.txt), Apache-2.0 | What Rattle's `examples/zlib` took from them. crates/gzip/NOTICE has their copyright lines |
| [file-type](https://github.com/sindresorhus/file-type) 22.0.1, Copyright (c) Sindre Sorhus | [MIT](licenses/file-type.txt) | `crates/server/src/sniff.rt` finds a file's type by its signatures and in its order |
| [atproto](https://github.com/bluesky-social/atproto), Copyright (c) Bluesky Social PBC, and Contributors | [MIT](licenses/bluesky-social.txt) or Apache-2.0 | The lexicon documents in `crates/lexicon/src/documents`, the list of reserved handles in `crates/server/src/reserved.rt`, texts of messages, and test files in `vectors/data/interop` and `vectors/crypto` |
| [indigo](https://github.com/bluesky-social/indigo) and the PLC directory's test files, by the same | the same | `vectors/codec/cars`, `vectors/tree-specs/firehose`, `deploy/tools/testdata` |
| [social-app](https://github.com/bluesky-social/social-app), by the same | the same as MIT | Sentences from its documentation and translations, as filling in `vectors/gzip/inputs`. The accounts and posts there are made up |
| [atmos](https://github.com/jcalabro/atmos), Copyright (c) 2025 Jim Calabro | [MIT](licenses/atmos.txt) or Apache-2.0 | `vectors/tree/commit-proof-fixtures.json`, `vectors/tree/example_keys.txt`, and answers that it gave, in `vectors/` |
| [Unicode](https://www.unicode.org/) 17.0.0 | [Unicode-3.0](licenses/unicode.txt) | The classes of characters in `crates/lexicon` |
