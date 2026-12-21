// What the reference says of many texts in each string format, in its strict mode.
//
//   node syntax.mjs REFERENCE_DIR CASES_PER_FORMAT > syntax.tsv
//
// REFERENCE_DIR is a built checkout of bluesky-social/atproto. Each line is a format, 1 or 0, and the text in hexadecimal.
import { readFileSync, readdirSync } from 'node:fs'
import { join, dirname } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const [reference, count] = [process.argv[2], Number(process.argv[3])]
const { isStringFormat } = await import(
  pathToFileURL(join(reference, 'packages/lex/lex-schema/dist/core/string-format.js')).href
)

// mulberry32
let state = 0x5eed
const random = () => {
  state = (state + 0x6d2b79f5) | 0
  let t = Math.imul(state ^ (state >>> 15), 1 | state)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const below = (n) => Math.floor(random() * n)
const pick = (items) => items[below(items.length)]

const interop = join(dirname(fileURLToPath(import.meta.url)), '../interop')
const lines = (prefix) =>
  readdirSync(interop)
    .filter((name) => name.startsWith(prefix + '_'))
    .flatMap((name) => readFileSync(join(interop, name), 'utf8').split('\n'))
    .filter((line) => line !== '' && !line.startsWith('#'))

const label = (n) => 'a'.repeat(n)
const cids = [
  'bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a',
  'bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy',
  'bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi',
  'QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG',
  'zdj7WhuEjrB52m1BisYCtmjH1hSKa7yZ3jEZ9JcXaFRD51wVz',
  'k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r',
  'bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a======',
  'baeaaaa', 'baeaqaa', 'bae', 'b', 'Q', '', 'baeaqca3cmfqq', 'baeqcaibame',
]
const seeds = {
  'at-identifier': [...lines('atidentifier'), ...lines('did'), ...lines('handle')],
  'at-uri': [
    ...lines('aturi'),
    'at:space/did:plc:ewvi7nxzyoun6zhxrhs64oiz/app.bsky.group/default',
    'at:space/did:plc:ewvi7nxzyoun6zhxrhs64oiz/app.bsky.group/default/did:plc:44ybard66vv44zksje25o7dz/app.bsky.feed.post/3jui7kd54zh2y',
    'at:space/did:plc:abc/app.bsky.group/default#/a%20b',
    'at://did:plc:abc/app.bsky.feed.post/self#/%E2%82%AC/x',
    'at://did:plc:abc#/%C0%80', 'at://did:plc:abc#/%ED%A0%80', 'at://did:plc:abc#/%F4%90%80%80', 'at://did:plc:abc#/%E2%82a',
    'at://did:plc:abc#/%', 'at://did:plc:abc#/%4', 'at://did:plc:abc#/a%4', 'at://did:plc:abc#/%41', 'at://did:plc:abc#/%4g', 'at://did:plc:abc#/%g4', 'at://did:plc:abc#%41', 'at://did:plc:abc#/a%',
    'at://did:plc:abc#', 'at://did:plc:abc#/', 'at://did:plc:abc#/a#b', 'at://did:plc:abc?x=y', 'at://did:plc:abc/#/a',
    'at://alice.test/' + 'a.b.' + label(63) + '/' + 'k'.repeat(512), 'at://alice.test/a.b.c/' + 'k'.repeat(513),
    'at://did:web:' + 'x'.repeat(2036), 'at://did:web:' + 'x'.repeat(2037), 'at://a.b#/' + 'x'.repeat(8181), 'at://a.b#/' + 'x'.repeat(8182),
  ],
  cid: cids,
  datetime: [
    ...lines('datetime'), '0000-01-01T00:00:00Z', '0000-01-01T00:30:00+00:30', '0000-01-01T00:30:00+00:31', '0000-01-02T00:00:00+23:59',
    '9999-12-31T23:59:59Z', '9999-12-31T23:59:59-00:01', '9999-12-31T12:00:00-11:59', '9999-12-31T12:00:00-12:00', '2024-02-30T00:00:00Z',
    '2024-02-31T00:00:00Z', '2023-04-31T10:00:00.123456789+01:00', '2024-06-30T23:59:60Z', '2024-01-00T00:00:00Z', '2024-01-01T24:00:00Z',
    '1985-04-12T23:20:50.' + '1'.repeat(43) + 'Z', '1985-04-12T23:20:50.' + '1'.repeat(44) + 'Z', '1985-04-12T23:20:50.Z',
  ],
  did: [...lines('did'), 'did:a:' + 'b'.repeat(2042), 'did:a:' + 'b'.repeat(2043)],
  handle: [...lines('handle'), label(63) + '.' + label(63), label(64) + '.com', (label(63) + '.').repeat(3) + label(61), (label(63) + '.').repeat(3) + label(62)],
  language: [
    ...lines('language'), 'en-GB-oed', 'i-klingon', 'I-klingon', 'zh-min-nan', 'art-lojban', 'sgn-BE-FR', 'x-a-b', 'X-abcdefgh', 'x-abcdefghi', 'x',
    'de-DE-1996-1996', 'en-aaaaa-bbbbb-bbbbb', 'en-aaaaa-bbbbb-ccccc-BBBBB', 'en-aaaaa-bbbbb-aaaaab-1abc-1abd', 'en-1abc-abcde-1ABC', 'en-abcdefgh-abcdefg-abcdefgH', 'en-aaaaa-bbbbb-a-bbbbb-c-aaaaa',
    'en-a-bbb-b-ccc-A-ddd', 'en-0-bbb-9-ccc-0-ddd', 'en-0-bb-1-bb-2-bb-9-bb-a-bb-w-bb-y-bb-z-bb', 'sl-rozaj-Rozaj', 'en-a-bbb-a-ccc', 'en-a-bbb-b-ccc-x-a', 'en-a', 'en-a-x-b', 'zh-cmn-Hans-CN', 'zh-abc-def-ghi-jkl', 'en-Latn-US-x-y',
    'abcd', 'EN', 'en-1abc', 'en-abcd1', 'en-US-1abc-abcde-u-co-phonebk-x-private', 'en-419', 'es-4195', 'en-a-bbbbbbbbb', 'en--US', 'en-', '-en',
  ],
  nsid: [...lines('nsid'), 'a.b.' + label(63), 'a.b.' + label(64), ('a' + label(62) + '.').repeat(4) + 'c'.repeat(61), ('a' + label(62) + '.').repeat(4) + 'c'.repeat(62), 'a.1.c', '1.b.c', 'a.b.1', 'a.b-c.d', 'a.b.c-d'],
  'record-key': [...lines('recordkey'), '.', '..', '...', 'a..', 'k'.repeat(512), 'k'.repeat(513)],
  'space-ref': [
    'at:space/did:plc:ewvi7nxzyoun6zhxrhs64oiz/app.bsky.group/default', 'at:space/did:plc:abc/app.bsky.group/default#/a', 'at:space/did:plc:abc/app.bsky.group/default/',
    'at:space/did:plc:abc/app.bsky.group/default/did:plc:abc/app.bsky.feed.post/3jui7kd54zh2y', 'at:space/alice.test/app.bsky.group/default',
  ],
  tid: [...lines('tid'), '2222222222222', 'jzzzzzzzzzzzz', 'kzzzzzzzzzzzz', '7777777777777'],
  uri: [
    'https://example.com/a', 'https://example.com/ü', 'mailto:a@b', 'a:b', 'a:/b', 'a://b', 'a:///b', 'a://', 'a:', 'a+b.c-d:x', '1a:b', 'https:// a', 'a:b c',
    ...['\u0009', '\u000b', '\u001c', '\u0085', '\u00a0', '\u1680', '\u180e', '\u2000', '\u200a', '\u200b', '\u2028', '\u2029', '\u202f', '\u205f', '\u2060', '\u3000', '\ufeff']
      .flatMap((space) => ['a:b' + space + 'c', 'a:' + space, 'a:b' + space]),
  ],
}
const alphabets = {
  datetime: '0123456789012345678901234567890123456789-:.TZ+t ',
  language: 'abxXzA0129-',
  tid: '234567abcdefghijklmnopqrstuvwxyz1',
  cid: 'abcdefghijklmnopqrstuvwxyz234567Q=1',
  uri: 'ab:/+.- \u00a0\u3000é1',
}
const usual = 'abzAZ019.-_:~%#/?@ é'

const change = (text, alphabet) => {
  const characters = [...text]
  for (let turns = 1 + below(3); turns > 0; turns--) {
    const at = below(characters.length + 1)
    const roll = random()
    if (roll < 0.4) characters[at < characters.length ? at : 0] = pick(alphabet)
    else if (roll < 0.65) characters.splice(at, 0, pick(alphabet))
    else if (roll < 0.9) characters.splice(at, 1)
    else characters.splice(at, 0, ...characters.slice(at, at + 1 + below(8)))
  }
  return characters.join('')
}

for (const [format, texts] of Object.entries(seeds)) {
  const alphabet = [...(alphabets[format] ?? usual)]
  const seen = new Set()
  const put = (text) => {
    if (seen.has(text)) return
    seen.add(text)
    const verdict = isStringFormat(text, format, { strict: true }) ? 1 : 0
    process.stdout.write(`${format}\t${verdict}\t${Buffer.from(text).toString('hex')}\n`)
  }
  texts.forEach(put)
  // Mostly from the good ones, since a change of a bad one is seldom good.
  const good = texts.filter((text) => text.length < 200 && isStringFormat(text, format, { strict: true }))
  for (let i = 0; i < count; i++) put(change(pick(random() < 0.85 ? good : texts), alphabet))
}
