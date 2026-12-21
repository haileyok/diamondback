// What JavaScript and the reference make of many JSON documents.
//
//   node json.mjs REFERENCE_DIR JSON_TEST_SUITE_DIR CASES OUT_DIR
//
// It writes three files of lines with fields between tabs. Bytes are in hexadecimal.
//   json-parse.tsv     name, source, what JSON.parse gives, what body-parser gives. The last two are "ok" and JSON.stringify's text, or "no" and
//                      the message.
//   json-bodies.tsv    name, how deep the records are in the body, the body (or nothing, as the name says it), "ok" and the
//                      record's CBOR (or "long"), or "no" and the message. As createRecord and applyWrites read a body.
//   json-strict.tsv    source, and for depths 0, 3 and 256 of jsonToLex in its strict mode "ok" and the CBOR, or "no" and the message.
//   json-cbor.tsv      CBOR, and the reference's JSON for it.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join } from 'node:path'
import { Readable } from 'node:stream'
import { pathToFileURL } from 'node:url'

const [reference, suite, count, out] = [process.argv[2], process.argv[3], Number(process.argv[4]), process.argv[5]]
const load = (path) => import(pathToFileURL(join(reference, path)).href)
const { jsonToLex, lexStringify } = await load('packages/lex/lex-json/dist/index.js')
const { encode, decode } = await load('packages/lex/lex-cbor/dist/index.js')
const bodyParser = createRequire(join(reference, 'packages/xrpc-server/package.json'))('body-parser')

let state = 0xbeef
const random = () => {
  state = (state + 0x6d2b79f5) | 0
  let t = Math.imul(state ^ (state >>> 15), 1 | state)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const below = (n) => Math.floor(random() * n)
const pick = (items) => items[below(items.length)]
const hex = (bytes) => Buffer.from(bytes).toString('hex')

const attempt = (run) => {
  try {
    return ['ok', run()]
  } catch (error) {
    return ['no', error.message]
  }
}
const readBody = (bytes) =>
  new Promise((resolve) => {
    const request = Readable.from([bytes])
    request.headers = { 'content-type': 'application/json', 'content-length': String(bytes.length) }
    bodyParser.json({ limit: 10_000_000 })(request, {}, (error) =>
      resolve(error ? ['no', error.message] : ['ok', JSON.stringify(request.body)]))
  })

// ---- Sources by hand
const cid = 'bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a'
const raw = 'bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy'
const nested = (depth, open, close, inside) => open.repeat(depth) + inside + close.repeat(depth)
const hand = [
  '', ' ', '\n', '\ufeff', '\ufeff{}', '\ufeff\ufeff{}', '{}', '[]', ' { } ', 'null', '1', '"a"', '  "abc" ', 'true', 'undefined', 'NaN', 'Infinity', '[object Object]',
  '#', '\u20ac', '\u{1f600}', '  \u{1f600}{"a":1}', '\u{1f600}'.repeat(12), '{"a":\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}\u{1f600}}',
  '{"a":1,"a":2}', '{"a":1,"b":2,"a":3}', '{"a":{"b":1,"b":{"c":1,"c":2}},"a":{"b":1,"b":2}}', '{"b":1,"2":1,"a":1,"10":1,"1":1,"01":1,"-1":1,"1.0":1,"4294967294":1,"4294967295":1,"4294967296":1}',
  '{"1":"a","1":"b","0":"c"}', '{"\\u0031":1,"0":2,"1":3}', '{"__proto__":1}', '{"__proto__":{"a":1},"a":2}', '{"":1,"":2}', '{"a":1,"\\u0061":2}',
  ...['0', '-0', '1.0', '1e3', '1E+3', '-1e-3', '100e-2', '0.1', '1.5', '-0.0', '0e5', '9007199254740991', '9007199254740992', '9007199254740993', '-9007199254740991', '-9007199254740992',
    '9007199254740990.9', '9007199254740990.4', '9007199254740991.4', '9007199254740991.5', '1e400', '-1e400', '1e-400', '123456789012345', '1234567890123456', '12345678901234567890', '1e15', '1e16', '1e21', '1e22', '1.5e300', '5e-324', '1e-6', '1e-7', '0.000001234', '0.0000001234', '123456789.125', '1e20', '123e18', '1.7976931348623157e308', '1.7976931348623159e308', '4.35', '0.3', '2.5e-7',
    '01', '-', '-a', '-€', '1€', '1.€', '1e€', '1.', '1.a', '1e', '1e+', '1ea', '.5', '+1', '00', '-01', '0x1', '1_0', '-Infinity', '--1', '1 2', '1e5.5'].flatMap((n) => [n, `{"a":${n}}`, `[${n}]`, `[1,${n},2]`]),
  ...['\\ud83d', '\\ude00', '\\ud83d\\ude00', '\\ude00\\ud83d', '\\ud83d\\ud83d\\ude00', '\\ud83dx\\ude00', '\\ud83d\\n\\ude00', '\\uD83D\\uDE00', '\\ufffd', '\\u0000', '\\u001f', '\\u007f', '\\u2028', '\\u20ac', '\\"\\\\\\/\\b\\f\\n\\r\\t', '\\x', '\\é', '\\ÿ', '\\Ā', '\\€', '\\\u{1f600}', '\\u12€', '\\ué', '\\u12', '\\u12g4', '\\u', '\\', '\\ud83d\\u', '\\ud83d\\u0041', '\\uFFFF', '\u2028\u2029', '\u007f\u0080', '\ud7ff', '\ud83d\\ude00']
    .flatMap((t) => [`"${t}"`, `{"a":"${t}"}`, `{"${t}":1}`, `{"${t}":1,"\ufffd":2,"b":3}`, `[["${t}"]]`]),
  '{"\\ud83d":1,"\\ufffd":2}', '{"\\ud83d":1,"\\ude00":2,"a":3}', '{"x":{"\\ud83d":1,"\\ufffd":2}}', '{"x":[{"\\ud83d":{"\\ud801":1,"\\ud802":2},"\\ude00":{"b":1}}]}',
  '"\t"', '"\n"', '"a\u0001b"', '{"a\nb":1}', '"', '"abc', '{"a', '{"a"', '{"a" 1}', '{"a":', '{"a":}', '{"a":1', '{"a":1,', '{"a":1,}', '{"a":1 "b":2}', '{,}', '{1:2}', "{'a':1}", '{a:1}', '{"a":1}}', '{"a":1} x', '[', '[1', '[1,', '[1,]', '[,]', '[1 2]', '[1}', '{"a":[}', ']', '}', ',', ':',
  't', 'tr', 'tru', 'trux', 'tru€', 'nul', 'nulL', 'fals ', 'falsey', '{"a":tru}', '{"a":nul', '[true false]', '{"a":\n\r\n\r 1,\n "b" x}', '{\r\n"a": 1,\r\n"b": 2,\r\n}', '{"é€\u{1f600}":\n  "\u{1f600}" x}',
  '{"error":"' + 'x'.repeat(30) + '" y}', '{"a":1}' + ' '.repeat(30) + 'z', ' '.repeat(30) + 'z', 'z' + ' '.repeat(30), 'zz' + ' '.repeat(9), 'abcdefghijklmnopqrst', 'abcdefghijklmnopqrstu', '{"a":abcdefghijklmnop}', '{"a":1}abcdefghijklmno',
  '[1]abc', '\u00a0{}', '\u000b{}', '{"a":1}\u0000', '\u0000', '[\u0000]', '/* */{}', '{"a":1}//', '{"a":Infinity}', '{"a":undefined}',
  // The data model
  ...[
    `{"$link":"${cid}"}`, `{"$link":"${raw}"}`, `{"$link":"${cid}","a":1}`, `{"$link":""}`, `{"$link":1}`, `{"$link":null}`, `{"$link":{}}`, `{"$link":"QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG"}`,
    `{"$link":"zdpuAuTRAfHpQEB7WUumejXCRy7AT1N9LqcLttx8QCzRkGuuZ"}`, `{"$link":"zdj7WhuEjrB52m1BisYCtmjH1hSKa7yZ3jEZ9JcXaFRD51wVz"}`, `{"$link":"k2jmtxseaiaqpd6hxhrjqgfe4grmf7ysqs5w8njc53h7dgarj7u7b0pc"}`, `{"$link":"${cid}======"}`, `{"$link":"${cid.toUpperCase()}"}`, `{"$link":"bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi"}`,
    `{"$link":"${cid}","$link":"x"}`, `{"$link":"\\ud83d"}`,
    ...['', 'YQ', 'YQ=', 'YQ==', 'YQ===', 'Y', 'Y===', 'YWI', 'YWI=', 'YWI==', 'YWJj', 'YWJj=', 'YWJj==', 'YWJjZA==', '=', '==', '_-8', '/+8=', 'a b=', 'YQ\\n==', 'YR==', '!!!!', 'YWJ!', 'YWJjY', 'YWJjYWJjYWJj', '++--', 'YW=j', 'é'].map((b) => `{"$bytes":"${b}"}`),
    `{"$bytes":1}`, `{"$bytes":"YQ","a":1}`, `{"$bytes":"YQ","$link":"x"}`, `{"$bytes":null}`,
    `{"$type":1}`, `{"$type":null}`, `{"$type":[]}`, `{"$type":{}}`, `{"$type":true}`, `{"$type":""}`, `{"$type":"a"}`, `{"$type":"\\ud83d"}`, `{"$type":"blob"}`,
    `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":10}`, `{"size":10,"ref":{"$link":"${raw}"},"$type":"blob","mimeType":"/"}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":-1}`,
    `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":1.5}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":1e3}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":-0}`, `{"$type":"blob","mimeType":"image","ref":{"$link":"${raw}"},"size":1}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${cid}"},"size":1}`,
    `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}","a":1},"size":1}`, `{"$type":"blob","mimeType":"image/png","ref":"${raw}","size":1}`, `{"$type":"blob","mimeType":"image/png","ref":["$link"],"size":1}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"},"size":1,"alt":""}`, `{"$type":"blob","mimeType":"image/png","ref":{"$link":"${raw}"}}`, `{"$type":"blob","cid":"x","mimeType":"image/png"}`, `{"cid":"${raw}","mimeType":"image/png"}`,
    `{"$type":"blob","mimeType":"image/\\ud83d","ref":{"$link":"${raw}"},"size":1}`,
  ].flatMap((t) => [t, `{"a":${t}}`, `[${t}]`, `{"text":"b","record":{"list":[1,${t}]}}`]),
  nested(4, '[', ']', ''), nested(5, '[', ']', ''), nested(4, '{"a":', '}', '1'), nested(5, '{"a":', '}', '1'), nested(1, '[', ']', '1'), nested(2, '[', ']', '1'), nested(256, '[', ']', '1'), nested(257, '[', ']', '1'), nested(258, '[', ']', '1'), nested(259, '[', ']', '1'), nested(257, '{"a":', '}', '1'), nested(258, '{"a":', '}', '1'),
  nested(257, '[', ']', `{"$link":"${cid}"}`), nested(257, '[', ']', '{"$link":"x"}'), nested(257, '[', ']', '{}'), nested(256, '[', ']', '1.5'), nested(258, '[', ']', '1.5'),
  JSON.stringify({ ['k'.repeat(8192)]: 1 }), JSON.stringify({ ['k'.repeat(8193)]: 1 }), JSON.stringify({ ['"\n\u0001€' + 'k'.repeat(8192)]: 1 }), JSON.stringify({ ['abcdefghi\u{1f600}' + 'k'.repeat(8192)]: 1 }), JSON.stringify({ ['é'.repeat(4097)]: 1 }),
  '[' + '0,'.repeat(131071) + '0]', '[' + '0,'.repeat(131072) + '0]',
  '{' + Array.from({ length: 40 }, (_, i) => `"k${(i * 7) % 20}":${i}`).join(',') + '}', // repeated keys, but no index
  '{' + Array.from({ length: 17 }, (_, i) => `"k${i % 16}":${i}`).join(',') + '}',
  '{' + Array.from({ length: 40 }, (_, i) => `"${(i * 7) % 23}${i % 3 ? '' : 'x'}":${i}`).join(',') + '}',
]

// ---- Sources by chance
const texts = ['a', 'b', '$type', '$link', '$bytes', 'é', '\u{1f600}', '1', '0', '10', '', '\\"', '\\ud83d', '\\ufffd', 'text', 'blob', '\\n', '__proto__', '\u2028']
const make = (depth) => {
  const roll = random()
  if (depth > 0 && roll < 0.3) return '{' + Array.from({ length: below(5) }, () => `${pick(['', '', ' '])}"${pick(texts)}"${pick(['', '', ' ', '\n'])}:${make(depth - 1)}`).join(',') + '}'
  if (depth > 0 && roll < 0.5) return '[' + Array.from({ length: below(5) }, () => make(depth - 1)).join(pick([',', ', ', ',\r\n'])) + ']'
  if (roll < 0.7) return `"${pick(texts)}${pick(texts)}"`
  if (roll < 0.9) return pick(['0', '1', '-1', '12', '-0', '1.0', '1e3', '1.5', '256', '65536', '4294967296', '9007199254740991', '-9007199254740991', '1e21', '24', '23', '-25'])
  return pick(['true', 'false', 'null'])
}
const damage = (source) => {
  const characters = [...source]
  const at = below(characters.length + 1)
  const roll = random()
  if (roll < 0.35) characters.splice(at, 1)
  else if (roll < 0.7) characters.splice(at, 0, pick([...'{}[],:"\\ \n\r0123-.eEtfnu\u0001é\u{1f600}/']))
  else if (roll < 0.9) characters.length = at
  else characters.splice(at, 1 + below(3), ...pick(['null', 'tru', '\\u12', '"', '1.', '1e', '}}']))
  return characters.join('')
}
const sources = hand.map((source, i) => [`hand-${i}`, Buffer.from(source)])
for (const name of readdirSync(join(suite, 'test_parsing')).sort()) {
  const source = readFileSync(join(suite, 'test_parsing', name))
  // Two have 100,000 levels, which JavaScript takes and we don't.
  if (source.length < 50_000) sources.push([name, source])
}
for (const bad of ['ff', 'c3', 'e282', 'f09f98', 'eda080', 'c080', 'f4908080', '80', 'e2ff82', 'f09fff98']) {
  sources.push([`bytes-${bad}`, Buffer.concat([Buffer.from('{"a":"x'), Buffer.from(bad, 'hex'), Buffer.from('y"}')])])
  sources.push([`bytes-key-${bad}`, Buffer.concat([Buffer.from('{"x'), Buffer.from(bad, 'hex'), Buffer.from('":1,"x\ufffd":2}')])])
  sources.push([`bytes-out-${bad}`, Buffer.concat([Buffer.from('{"a":'), Buffer.from(bad, 'hex'), Buffer.from('}')])])
  sources.push([`bytes-first-${bad}`, Buffer.from(bad + '7b7d', 'hex')])
}
for (let i = 0; i < count; i++) {
  const source = make(4)
  sources.push([`made-${i}`, Buffer.from(source)])
  sources.push([`damaged-${i}`, Buffer.from(damage(random() < 0.5 ? source : pick(hand).slice(0, 200)))])
}

const parsed = []
const strict = []
const pairs = new Map()
const seen = new Set()
for (const [name, source] of sources) {
  if (seen.has(source.toString('latin1'))) continue
  seen.add(source.toString('latin1'))
  const text = new TextDecoder('utf-8', { ignoreBOM: true }).decode(source)
  const plain = attempt(() => JSON.stringify(JSON.parse(text)))
  const body = await readBody(source)
  if (source.length < 20_000) parsed.push([name, hex(source), plain[0], hex(plain[1]), body[0], hex(body[1])].join('\t'))
  if (plain[0] !== 'ok') continue
  const results = [0, 3, 256].map((maxNestedLevels) => {
    const [verdict, lex] = attempt(() => jsonToLex(JSON.parse(text), { strict: true, maxNestedLevels }))
    if (verdict === 'no') return ['no', hex(lex)]
    const [encodes, cbor] = attempt(() => encode(lex))
    if (encodes === 'no') return ['unencodable', hex(cbor)]
    if (cbor.length < 20_000) pairs.set(hex(cbor), null)
    return ['ok', hex(cbor)]
  })
  if (source.length < 20_000) strict.push([hex(source), ...results.flat()].join('\t'))
  else strict.push([hex(source).length > 400_000 ? `zeros-${(source.length - 1) / 2}` : hex(source), ...results.map(([v, r]) => (v === 'ok' ? [v, 'long'] : [v, r])).flat()].join('\t'))
}
// CBOR that no strict JSON becomes, but an imported repo may hold
for (const more of ['a16161fb3ff8000000000000', 'a16161fb8000000000000000', 'a16161fb0000000000000001', 'a16161fb7fefffffffffffff', 'a16161fbc08f400000000000', 'a16161fb3e7ad7f29abcaf48', 'a16161fb444b1ae4d6e2ef50', '81fb4197d78400000000', 'fb3ff0000000000000'])
  pairs.set(more, null)
const lines = []
for (const bytes of pairs.keys()) {
  const [verdict, json] = attempt(() => lexStringify(decode(Buffer.from(bytes, 'hex')), { strict: false }))
  // Two keys with halves of surrogate pairs, which are the same key in CBOR.
  lines.push([bytes, verdict, hex(json)].join('\t'))
}
writeFileSync(join(out, 'json-parse.tsv'), parsed.join('\n') + '\n')
// Bodies of createRecord (records 1 deep) and applyWrites (3 deep) as the endpoints read them, at the limits
const bodies = []
const link = `{"$link":"${raw}"}`
const leaves = ['0', link, '{"$bytes":"AQID"}', `{"$type":"blob","mimeType":"a/b","ref":${link},"size":3}`, '{"$bytes":"*"}']
for (const [records, wrap] of [[1, (r) => `{"record":${r}}`], [3, (r) => `{"writes":[{"value":${r}}]}`]]) {
  for (const levels of [255, 256, 257, 258, 259, 260, 300]) {
    for (const leaf of leaves) for (const [open, close] of [['[', ']'], ['{"a":', '}']]) {
      bodies.push([`nested ${records} ${levels}`, records, wrap(`{"a":${nested(levels - 1, open, close, leaf)}}`)])
    }
  }
  for (const members of [131_072, 131_073]) bodies.push([`members ${members}`, records, wrap(`{${Array.from({ length: members }, (_, i) => `"k${i}":0`).join(',')}}`)])
  // Items are counted for each container and not in total.
  for (const [a, b] of [[70_000, 70_000], [131_072, 131_072], [131_072, 131_073]]) {
    bodies.push([`zeros ${a} ${b}`, records, wrap(`{"a":[${Array(a).fill(0)}],"b":[${Array(b).fill(0)}]}`)])
  }
}
writeFileSync(join(out, 'json-bodies.tsv'), bodies.map(([name, records, text]) => {
  const [verdict, result] = attempt(() => {
    const body = jsonToLex(JSON.parse(text), { strict: true, maxNestedLevels: 256 + records })
    const bytes = encode(records === 1 ? body.record : body.writes[0].value)
    decode(bytes)
    return Buffer.from(bytes).toString('hex')
  })
  const short = /^(zeros|members)/.test(name) ? '' : hex(text)
  return [name, records, short, verdict, verdict === 'ok' ? (short ? result : 'long') : hex(result)].join('\t')
}).join('\n') + '\n')
writeFileSync(join(out, 'json-strict.tsv'), strict.join('\n') + '\n')
writeFileSync(join(out, 'json-cbor.tsv'), lines.join('\n') + '\n')
console.log(parsed.length, 'parsed,', strict.length, 'strict,', lines.length, 'pairs')
