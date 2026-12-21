// What the benchmark runs on: bodies of createRecord, the records as the reference stores them, and queries.
//
//   node inputs.mjs REFERENCE_DIR OUT_DIR
//
//   NAME.json      the body
//   NAME.cbor      the record in it
//   queries.tsv    a name, the method, and the names and values of the query in turn

import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [reference, out] = process.argv.slice(2)
const load = (path) => import(pathToFileURL(join(reference, path)).href)
const { jsonToLex } = await load('packages/lex/lex-json/dist/index.js')
const { encode } = await load('packages/lex/lex-cbor/dist/index.js')

const did = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const cid = 'bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a'
const blob = (size) => ({
  $type: 'blob',
  ref: { $link: 'bafkreibjfgx2gprinfvicegelk5kosd6y2frmqpqzwqkg7usac74l3t2v4' },
  mimeType: 'image/jpeg',
  size,
})
const subject = { uri: `at://${did}/app.bsky.feed.post/3l6oveex3ii2l`, cid }
const createdAt = '2026-12-18T12:34:56.789Z'
const post = (text, rest) => ({ $type: 'app.bsky.feed.post', text, createdAt, ...rest })

const feature = (byteStart, byteEnd, it) => ({
  $type: 'app.bsky.richtext.facet',
  index: { byteStart, byteEnd },
  features: [it],
})
const records = {
  short: post('good morning, it is snowing here', { langs: ['en'] }),
  rich: post(
    'Two pictures from this morning’s walk with @alice.example.com ☃️ — more at example.com/walks\n\nIt’s “cold”, but #snow!',
    {
      langs: ['en', 'pt-BR'],
      facets: [
        feature(45, 63, { $type: 'app.bsky.richtext.facet#mention', did }),
        feature(81, 98, { $type: 'app.bsky.richtext.facet#link', uri: 'https://example.com/walks?from=2026-12-18' }),
        feature(125, 130, { $type: 'app.bsky.richtext.facet#tag', tag: 'snow' }),
      ],
      embed: {
        $type: 'app.bsky.embed.images',
        images: [
          { alt: 'A path between birches, with snow on it', image: blob(412345), aspectRatio: { width: 1536, height: 2048 } },
          { alt: 'A frozen lake', image: blob(398211), aspectRatio: { width: 2048, height: 1536 } },
        ],
      },
      reply: { root: subject, parent: subject },
    },
  ),
  like: { $type: 'app.bsky.feed.like', subject, createdAt },
  follow: { $type: 'app.bsky.graph.follow', subject: did, createdAt },
  profile: {
    $type: 'app.bsky.actor.profile',
    displayName: 'Alice ❄️',
    description: 'Walks, birds and the odd recipe.\nPictures are mine, words too.\n\nexample.com',
    avatar: blob(98211),
    banner: blob(498211),
    createdAt,
  },
  // 300 graphemes in 2,980 bytes: as long as a post may be.
  longest: post('👩‍🚀'.repeat(248) + 'ab 日本'.repeat(9) + 'xyzxyzx'),
  // Ten times as many graphemes as a post may have, in as many bytes as it may have. It is refused.
  refused: post('snowy day '.repeat(300)),
}

mkdirSync(out, { recursive: true })
for (const [name, record] of Object.entries(records)) {
  const body = { repo: did, collection: record.$type, record }
  if (name === 'profile') body.rkey = 'self'
  writeFileSync(join(out, `${name}.json`), JSON.stringify(body))
  writeFileSync(join(out, `${name}.cbor`), encode(jsonToLex(record, { strict: true })))
}
const queries = [
  ['getRecord', 'com.atproto.repo.getRecord', 'repo', did, 'collection', 'app.bsky.feed.post', 'rkey', '3l6oveex3ii2l'],
  ['listRecords', 'com.atproto.repo.listRecords', 'repo', did, 'collection', 'app.bsky.feed.post', 'limit', '100', 'cursor', '3l6oveex3ii2l'],
  ['getBlob', 'com.atproto.sync.getBlob', 'did', did, 'cid', 'bafkreibjfgx2gprinfvicegelk5kosd6y2frmqpqzwqkg7usac74l3t2v4'],
]
writeFileSync(join(out, 'queries.tsv'), queries.map((line) => line.join('\t') + '\n').join(''))
