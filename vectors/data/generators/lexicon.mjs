// What the reference says about records, parameters and input bodies, right and wrong ones.
//
//   node lexicon.mjs REFERENCE_DIR CASES OUT_DIR
//
// REFERENCE_DIR is a built checkout of atproto. CASES is how many values of each record and input are made up. Every text in the
// files is JSON, and a line has tabs between:
//
//   lexicon-records.tsv   collection, record key, where the record is, the record, "valid", "unknown" or the message
//   lexicon-params.tsv    method, the query's names and values, "ok" and the parameters, or "no" and the message
//   lexicon-inputs.tsv    method, the body, "ok" and what the handler gets, or "no" and the message
//   graphemes.tsv         a text, how many graphemes Intl.Segmenter counts

import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [reference, count, out] = [process.argv[2], Number(process.argv[3]), process.argv[4]]
const load = (path) => import(pathToFileURL(join(reference, path)).href)
const { jsonToLex, lexStringify } = await load('packages/lex/lex-json/dist/index.js')
const { walk, Procedure, Query, Subscription, LexValidationError } = await load('packages/lex/lex-schema/dist/index.js')
const { validateRecord } = await load('packages/pds/dist/repo/prepare.js')
const lexicons = await load('packages/pds/dist/lexicons/index.js')

let state = 0xc0de
const random = () => {
  state = (state + 0x6d2b79f5) | 0
  let t = Math.imul(state ^ (state >>> 15), 1 | state)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const below = (n) => Math.floor(random() * n)
const pick = (items) => items[below(items.length)]
const chance = (p) => random() < p

// ---- The documents, as they were fetched
const documents = new Map()
const root = join(reference, 'packages/pds/lexicons')
for (const path of readdirSync(root, { recursive: true }).sort()) {
  if (!path.endsWith('.json')) continue
  const document = JSON.parse(readFileSync(join(root, path), 'utf8'))
  documents.set(document.id, document)
}
const resolve = (ref, from) => {
  const [id, name] = ref.split('#')
  return { def: documents.get(id || from).defs[name || 'main'], id: id || from, name: name || 'main' }
}

// ---- Values
const samples = (name) =>
  readFileSync(new URL(`../interop/${name}.txt`, import.meta.url), 'utf8').split('\n').filter((line) => line && !line.startsWith('#'))
const formats = {
  'at-identifier': [samples('atidentifier_syntax_valid'), samples('atidentifier_syntax_invalid')],
  'at-uri': [samples('aturi_syntax_valid'), samples('aturi_syntax_invalid')],
  cid: [['bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a', 'QmbWqxBEKC3P8tqsKc98xmWNzrzDtRLMiMPL8wBuTGsMnR'], ['bafy', 'zb2rhe5P4gXftAwvA4eXQ5HJwsER2owDyS9sKaQRRVQPn93bA', '']],
  datetime: [samples('datetime_syntax_valid'), samples('datetime_syntax_invalid')],
  did: [samples('did_syntax_valid'), samples('did_syntax_invalid')],
  handle: [samples('handle_syntax_valid'), samples('handle_syntax_invalid')],
  language: [['en', 'pt-BR', 'zh-Hant-TW', 'i-klingon', 'x-private'], ['', 'e', 'english-', 'en_US', '123']],
  nsid: [samples('nsid_syntax_valid'), samples('nsid_syntax_invalid')],
  'record-key': [samples('recordkey_syntax_valid'), samples('recordkey_syntax_invalid')],
  'space-ref': [['ats://did:plc:asdf123/com.example.forum/general', 'at://did:plc:asdf123/space/com.example.forum/general'], ['at://did:plc:asdf123', 'did:plc:asdf123', '']],
  tid: [samples('tid_syntax_valid'), samples('tid_syntax_invalid')],
  uri: [['https://example.com/a?b#c', 'did:plc:asdf123', 'dns:x'], ['example.com', 'https:', '://', 'https://a b', '']],
}
const cids = ['bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a', 'bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy']
const oddCids = ['QmbWqxBEKC3P8tqsKc98xmWNzrzDtRLMiMPL8wBuTGsMnR', 'zb2rhe5P4gXftAwvA4eXQ5HJwsER2owDyS9sKaQRRVQPn93bA', cids[0] + '=']
const clusters = ['a', 'b', ' ', 'é', 'e\u0301', '€', '🦋', '👨‍👩‍👧‍👦', '🇧🇪', '🇧', 'न', 'क्षि', '각', 'ᄀ', '\r\n', '\u200d', '👍🏽', 'ﷺ', '\u0600', '❤️', 'y\u0308\u0323']
const words = (n) => Array.from({ length: n }, () => pick(clusters)).join('')
const ofLength = (n) => (n > 5000 ? pick(['a', '€', '🦋']).repeat(Math.ceil(n / 4) + below(3)) : words(n))
const small = () => pick([0, 1, -1, 1.5, '', 'a', null, true, [], {}, ['a', 1, true], { $type: 'blob' }, { a: 1, b: { c: 2 }, 'c d': 3 }, { $link: cids[1] }, { $bytes: 'AQID' }, { $link: 'x' },
  { $bytes: '*' }, 'long '.repeat(60), '🦋'.repeat(140), 'x' + '🦋'.repeat(140), 'a\ud83db', '"\\\n', -0, 1e21, 9007199254740992, ['x'.repeat(300)], [[1, [2, 3, 4], 5], { 1: 1 }], { $type: 'a.b.c' }, { $type: 7 }, { cid: cids[0], mimeType: 'a/b' }])

/** A value for a schema. `wrong` is how probable it is that a part is wrong. */
const make = (def, id, depth, wrong) => {
  if (chance(wrong)) return small()
  switch (def.type) {
    case 'ref': {
      const found = resolve(def.ref, id)
      return makeDef(found, depth, wrong)
    }
    case 'union': {
      if (!def.refs.length || (!def.closed && chance(0.15))) return pick([{ $type: 'com.example.other', a: 1 }, { $type: '' }, { $type: 'x', $link: 'a' }])
      const found = resolve(pick(def.refs), id)
      const value = makeDef(found, depth, wrong)
      if (value === null || typeof value !== 'object' || Array.isArray(value)) return value
      if (chance(wrong)) return value
      return { $type: found.name === 'main' ? found.id : `${found.id}#${found.name}`, ...value }
    }
    case 'array': {
      let n = below(4)
      if (def.maxLength != null && chance(0.05 + wrong)) n = def.maxLength + below(2)
      else if (def.minLength != null && !chance(wrong)) n = def.minLength + below(2)
      if (depth <= 0) n = Math.min(n, def.minLength ?? 0)
      return Array.from({ length: Math.min(n, 1200) }, () => make(def.items, id, depth - 1, n > 10 ? wrong / 20 : wrong))
    }
    case 'object': return makeObject(def, id, depth, wrong)
    case 'boolean': return def.const ?? chance(0.5)
    case 'integer': {
      if (def.const != null) return def.const
      if (def.enum) return pick(def.enum)
      const [low, high] = [def.minimum ?? -10, def.maximum ?? (def.minimum ?? 0) + 100]
      return pick([low, high, low + below(high - low + 1), ...(chance(wrong) ? [low - 1, high + 1] : [])])
    }
    case 'string': {
      if (def.const != null && !chance(wrong)) return def.const
      if (def.enum && !chance(wrong)) return pick(def.enum)
      if (def.format) return pick(formats[def.format][chance(wrong * 2) ? 1 : 0])
      if (def.knownValues && chance(0.5)) return pick(def.knownValues)
      if ((def.maxGraphemes != null || def.maxLength != null) && chance(0.2)) {
        const most = Math.min(def.maxGraphemes ?? Infinity, def.maxLength ?? Infinity)
        return ofLength(Math.max(0, most + below(5) - 3))
      }
      if (def.minLength != null) return words(def.minLength + below(3))
      return words(below(8))
    }
    case 'bytes': return { $bytes: Buffer.alloc(def.maxLength != null && chance(0.3) ? def.maxLength + below(2) : below(9), 7).toString('base64').replace(/=+$/, '') }
    case 'cid-link': return { $link: pick(cids) }
    case 'blob': return {
      $type: 'blob',
      mimeType: pick([...(def.accept ?? []).map((it) => it.replace('*', 'x')), 'image/png', 'a/b']),
      ref: { $link: cids[1] },
      size: chance(0.2) && def.maxSize ? def.maxSize + below(2) : below(1000),
    }
    case 'unknown': return pick([{}, { a: [1, { b: null }], $type: 'x' }, { a: 1e300, b: { $link: cids[0] }, 'c d': [true] }, ...(chance(wrong * 3) ? [{ a: { 'b-c': [0, 1.5] } }, { a: 1.5 }, { $link: cids[0] }, []] : [])])
    case 'token': return 'a'
    default: throw new Error(def.type)
  }
}
const makeDef = ({ def, id, name }, depth, wrong) => {
  if (def.type === 'token') return name === 'main' ? id : `${id}#${name}`
  if (def.type === 'record') return { $type: id, ...makeObject(def.record, id, depth, wrong) }
  const value = make(def, id, depth, wrong)
  if (def.type === 'object' && value && typeof value === 'object' && !Array.isArray(value) && chance(0.1)) {
    return { ...value, $type: chance(wrong * 2) ? pick(['x', 1, null]) : name === 'main' ? id : `${id}#${name}` }
  }
  return value
}
const makeObject = (def, id, depth, wrong) => {
  const value = {}
  const keys = Object.keys(def.properties ?? {})
  if (chance(0.2)) keys.reverse()
  for (const key of keys) {
    const isRequired = def.required?.includes(key)
    if (isRequired ? chance(wrong) : depth <= 0 || chance(0.4)) continue
    if (def.nullable?.includes(key) && chance(0.2)) value[key] = null
    else value[key] = make(def.properties[key], id, depth - 1, wrong)
  }
  if (chance(0.1)) value[pick(['extra', '7', 'a b'])] = small()
  return value
}

const attempt = (run, words = (error) => error.message) => {
  try {
    return ['ok', run()]
  } catch (error) {
    if (!(error instanceof LexValidationError) && error.constructor.name !== 'InvalidRecordError' && !(error instanceof TypeError && /__proto__/.test(error.message))) throw error
    return ['no', words(error)]
  }
}

// ---- Records
const records = []
const addRecord = (collection, rkey, path, record) => {
  const text = JSON.stringify(record)
  let lex
  try {
    lex = jsonToLex(JSON.parse(text), { strict: true })
  } catch {
    return // The check before this one refuses it.
  }
  const [, result] = attempt(() => validateRecord(lex, rkey, { validationPath: path }))
  const at = '$' + path.map((it) => (typeof it === 'number' ? `[${it}]` : `.${it}`)).join('')
  records.push([collection, JSON.stringify(rkey), at, text, JSON.stringify(result)].join('\t'))
}
const keysFor = { tid: '3jzfcijpj2z2a', any: 'a', nsid: 'com.example.a' }
for (const [id, document] of documents) {
  const def = document.defs.main
  if (def?.type !== 'record') continue
  const right = keysFor[def.key] ?? def.key.replace('literal:', '')
  for (let i = 0; i < count; i++) {
    const value = makeObject(def.record, id, 5, i % 4 === 0 ? 0 : pick([0.01, 0.03, 0.1]))
    const path = chance(0.8) ? ['record'] : ['writes', below(12), 'record']
    addRecord(id, chance(0.95) ? right : pick(['self', 'a', '', '.', '3jzfcijpj2z2a', 'a/b', 'com.example', 'com.example.a', 'x'.repeat(513), '3jzfcijpj2z2aa', 'ü']), path, { $type: id, ...value })
  }
}
for (const id of ['com.example.record', 'app.bsky.feed.defs', 'app.bsky.feed.post#replyRef', 'com.atproto.repo.createRecord', 'com.atproto.lexicon.schemas']) addRecord(id, 'a', ['record'], { $type: id })
// Texts around what a post may have: 300 graphemes and 3,000 bytes. A text's bytes, its units of UTF-16 and its characters pass 300
// at different lengths.
const createdAt = '2026-12-18T12:34:56.789Z'
for (const [one, counts] of [['a', [299, 300, 301, 302, 450, 599, 600, 601, 3000, 3001]], ['é', [150, 151, 299, 300, 301]], ['日', [100, 101, 300, 301, 1000, 1001]],
  ['🦋', [75, 76, 150, 151, 299, 300, 301, 750]], ['👩‍🚀', [27, 28, 60, 61, 272]], ['🇩🇪', [75, 76, 300, 301, 375]], ['e\u0301', [100, 101, 150, 151, 299, 300, 301]], ['\r\n', [150, 151, 300, 301]]]) {
  for (const n of counts) addRecord('app.bsky.feed.post', '3jzfcijpj2z2a', ['record'], { $type: 'app.bsky.feed.post', text: one.repeat(n), createdAt })
}
writeFileSync(join(out, 'lexicon-records.tsv'), records.join('\n') + '\n')

// ---- Parameters, with the message that xrpc-server makes (util.ts, createSchemaParamsVerifier)
const methods = [...walk(lexicons)].filter((it) => it instanceof Procedure || it instanceof Query || it instanceof Subscription)
const params = []
const addParams = (method, entries) => {
  const query = new URLSearchParams(entries.map(([k, v]) => [k, String(v)]))
  const [verdict, result] = attempt(() => method.parameters.fromURLSearchParams(query),
    (error) => `Invalid ${method.nsid} params: ${error.issues.map((it) => it.message).join(', ')}`)
  const known = verdict === 'ok' ? Object.fromEntries(Object.entries(result).filter(([key]) => method.parameters.shapeValidators.has(key))) : result
  params.push([method.nsid, JSON.stringify([...query]), verdict, JSON.stringify(known)].join('\t'))
}
for (const method of methods) {
  const def = documents.get(method.nsid).defs.main.parameters
  const properties = def?.properties ?? {}
  const base = () => Object.entries(properties).filter(([key]) => def.required?.includes(key)).flatMap(([key, it]) => {
    const value = make(it, method.nsid, 3, 0)
    return Array.isArray(value) ? (value.length ? value : [make(it.items, method.nsid, 3, 0)]).map((one) => [key, one]) : [[key, value === '' ? 'a' : value]]
  })
  addParams(method, [])
  addParams(method, base())
  addParams(method, [...base(), ['unknown', 'a'], ['unknown', 'b'], ['', 'x'], ['other', '']])
  for (const [key, it] of Object.entries(properties)) {
    const inner = it.type === 'array' ? it.items : it
    const others = () => base().filter(([other]) => other !== key)
    const values = ['', ' ', 'a', '0', '1', '-1', '-0', '007', '1.5', '1e3', '+1', '0x10', '١', '9007199254740991', '9007199254740992', '-9007199254740993', '1'.repeat(400), 'true', 'false', 'TRUE', 'null',
      'x'.repeat(300), '🦋'.repeat(130), '\ufffd', '"\\\n', 'é', '{}', '%', ...(inner.format ? [...formats[inner.format][0].slice(0, 4), ...formats[inner.format][1].slice(0, 6)] : []),
      ...[inner.minimum, inner.maximum].filter((n) => n != null).flatMap((n) => [n - 1, n, n + 1]), ...(inner.enum ?? []), ...(inner.knownValues ?? []).slice(0, 2),
      ...[inner.minLength, inner.maxLength, inner.maxGraphemes].filter((n) => n != null && n < 5000).flatMap((n) => [words(n), 'a'.repeat(n + 1), '€'.repeat(Math.ceil(n / 3))])]
    addParams(method, others())
    for (const value of values) {
      addParams(method, [...others(), [key, value]])
      if (chance(0.3)) addParams(method, [[key, value], ...others()])
    }
    for (const value of [pick(values), pick(values), make(inner, method.nsid, 1, 0)]) {
      addParams(method, [...others(), [key, value], [key, make(inner, method.nsid, 1, 0)]])
      addParams(method, [[key, make(inner, method.nsid, 1, 0)], ...others(), [key, value], [key, value]])
    }
    if (it.maxLength != null) for (const n of [it.maxLength, it.maxLength + 1]) {
      const value = make(inner, method.nsid, 1, 0)
      if (n <= 200) addParams(method, [...others(), ...Array(n).fill([key, value])])
    }
  }
}
// A message shows at most 255 units of a text.
const getProfile = methods.find((it) => it.nsid === 'app.bsky.actor.getProfile')
for (const n of [253, 254, 255, 256, 257]) for (const text of ['x'.repeat(n), 'x' + '🦋'.repeat(n / 2), '€'.repeat(n - 1) + '🦋', '"'.repeat(n)]) addParams(getProfile, [['actor', text]])
writeFileSync(join(out, 'lexicon-params.tsv'), params.join('\n') + '\n')

// ---- Input bodies
const inputs = []
for (const method of methods) {
  const schema = method.input?.schema
  const def = documents.get(method.nsid).defs.main.input?.schema
  if (!schema) continue
  const texts = ['{}', '[]', JSON.stringify({ $link: cids[0] }), '{"a":[{"__proto__":1}]}', '{"$link":1,"__proto__":{}}']
  const add = (body) => body !== null && typeof body === 'object' && texts.push(JSON.stringify(body)) // The body parser refuses others.
  for (let i = 0; i < count; i++) add(make(def, method.nsid, 5, i % 4 === 0 ? 0 : pick([0.01, 0.03, 0.1])))
  // A link where a text is expected becomes its text.
  for (const [key, it] of Object.entries(def.properties ?? {})) {
    if (it.type === 'string') for (const $link of [...cids, ...oddCids]) add({ ...makeObject(def, method.nsid, 3, 0), [key]: { $link } })
  }
  // A key in the path to a number that is wrong
  if (method.nsid === 'com.atproto.repo.putRecord') {
    for (const key of ['', 'a', 'aB_9', '_', '_a', '$', '$a', 'a$', 'a$b', '9', '9a', 'a b', 'a-b', 'a.b', 'é', 'aé', '"', 'a\\', '\n', '🦋', 'constructor']) {
      for (const record of [{ [key]: 1.5 }, { a: [{ [key]: { [key]: [0, 1.5] } }] }]) add({ repo: 'a.b', collection: 'a.b.c', rkey: 'a', record })
    }
  }
  for (const text of texts) {
    const [verdict, result] = attempt(() => lexStringify(schema.parse(jsonToLex(JSON.parse(text)), { strict: true }), { strict: false }))
    inputs.push([method.nsid, text, verdict, verdict === 'ok' ? result : JSON.stringify(result)].join('\t'))
  }
}
writeFileSync(join(out, 'lexicon-inputs.tsv'), inputs.join('\n') + '\n')

// ---- Graphemes
const segmenter = new Intl.Segmenter()
const texts = new Set(['', 'a\r\nb', ...clusters])
const special = ['\r', '\n', '\u0000', '\u0300', '\u200d', '\u{1f1e6}', '\u{1f1e7}', '\u0600', '\u0903', '\u1100', '\u1161', '\u11a8', '\uac00', '\uac01', '\u{1f600}', '©', '\u0915', '\u0937', '\u094d', '\u093c', '\u{1f3fd}', '\ufe0f', 'a', '\u0b4d', '\u0b15', '\u200c']
for (const a of special) for (const b of special) texts.add(a + b)
for (let i = 0; i < count * 40; i++) texts.add(Array.from({ length: 1 + below(9) }, () => pick(chance(0.7) ? special : clusters)).join(''))
writeFileSync(join(out, 'graphemes.tsv'), [...texts].map((text) => `${JSON.stringify(text)}\t${[...segmenter.segment(text)].length}`).join('\n') + '\n')

const tally = (lines, at) => lines.filter((line) => line.split('\t')[at] === (at === 4 ? '"valid"' : 'ok')).length
console.log(`${records.length} records (${tally(records, 4)} valid), ${params.length} queries (${tally(params, 2)} ok), ${inputs.length} bodies (${tally(inputs, 2)} ok), ${texts.size} texts`)
