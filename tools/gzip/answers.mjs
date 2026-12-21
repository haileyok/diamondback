// Many different answers of each kind, so that no branch predictor learns one of them. Structure as the reference answers, text from
// public documentation and translations: $REFERENCE, as in tools/paths.sh, and $SOCIAL_APP, a checkout of github.com/bluesky-social/social-app,
// by default beside this one.
import fs from 'fs'
import path from 'path'
import { execSync } from 'child_process'
const beside = path.resolve(import.meta.dirname, '../../..')
const reference = process.env.REFERENCE || `${beside}/atproto`, app = process.env.SOCIAL_APP || `${beside}/social-app`
const out = process.argv[2]
let s = 12345n
const rnd = n => { s = (s * 6364136223846793005n + 1442695040888963407n) & 0xffffffffffffffffn; return Number((s >> 33n) % BigInt(n)) }
const pick = a => a[rnd(a.length)]
const md = execSync(`cat ${reference}/README.md $(find ${reference}/packages ${app}/docs -name '*.md' -not -path '*/node_modules/*' -not -name CHANGELOG.md | head -80)`, { maxBuffer: 1 << 28 }).toString()
const en = md.split(/\n+/).map(x => x.trim()).filter(x => x.length > 25 && x.length < 300 && !/[|`{}<]/.test(x))
const po = l => [...fs.readFileSync(`${app}/src/locale/locales/${l}/messages.po`, 'utf8').matchAll(/^msgstr "(.{12,280})"$/gm)].map(m => JSON.parse('"' + m[1].replace(/\\(?!["\\n])/g, '\\\\') + '"')).filter(x => !/[{<]/.test(x))
const texts = { en, ja: po('ja'), pt: po('pt-BR'), de: po('de') }
console.log(Object.entries(texts).map(([k, v]) => k + ' ' + v.length).join(', '))
const b32 = 'abcdefghijklmnopqrstuvwxyz234567', st = '234567abcdefghijklmnopqrstuvwxyz'
const b64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_'
const r = (n, a) => { let t = ''; while (n--) t += a[rnd(a.length)]; return t }
const cid = () => 'bafyrei' + r(52, b32), raw = () => 'bafkrei' + r(52, b32), did = () => 'did:plc:' + r(24, b32), tid = () => '3l' + r(11, st)
const people = Array.from({ length: 3000 }, did)
const words = en.join(' ').toLowerCase().match(/[a-z]{4,9}/g)
const handle = () => pick(words) + (rnd(3) ? '' : rnd(99)) + '.bsky.social'
const time = () => `202${4 + rnd(3)}-${String(1 + rnd(12)).padStart(2, 0)}-${String(1 + rnd(28)).padStart(2, 0)}T${String(rnd(24)).padStart(2, 0)}:${String(rnd(60)).padStart(2, 0)}:${String(rnd(60)).padStart(2, 0)}.${String(rnd(1000)).padStart(3, 0)}Z`
const text = lang => { const all = texts[lang]; let t = pick(all); if (rnd(4) === 0) t += '\n\n' + pick(all); if (rnd(6) === 0) t += ' ' + pick(['😂', '🔥', '❤️', '🙏', '👀']); return [...t].slice(0, 300).join('') }
const ref = () => ({ uri: `at://${pick(people)}/app.bsky.feed.post/${tid()}`, cid: cid() })
const post = lang => {
  const p = { text: text(lang), $type: 'app.bsky.feed.post', langs: [lang] }
  if (rnd(2)) p.reply = { root: ref(), parent: ref() }
  if (rnd(4) === 0) p.embed = { $type: 'app.bsky.embed.images', images: Array.from({ length: 1 + rnd(3) }, () => ({ alt: rnd(2) ? text(lang) : '', image: { $type: 'blob', ref: { $link: raw() }, mimeType: 'image/jpeg', size: rnd(976000) }, aspectRatio: { width: 1000 + rnd(1000), height: 1000 + rnd(1000) } })) }
  else if (rnd(6) === 0) p.embed = { $type: 'app.bsky.embed.record', record: ref() }
  else if (rnd(6) === 0) p.embed = { $type: 'app.bsky.embed.external', external: { uri: `https://${pick(words)}.com/${pick(words)}/${pick(words)}-${pick(words)}`, title: text(lang).slice(0, 80), description: text(lang), thumb: { $type: 'blob', ref: { $link: raw() }, mimeType: 'image/jpeg', size: rnd(976000) } } }
  if (rnd(5) === 0) p.facets = [{ index: { byteStart: rnd(40), byteEnd: 40 + rnd(40) }, features: [{ $type: 'app.bsky.richtext.facet#mention', did: pick(people) }] }]
  p.createdAt = time()
  return p
}
const rec = (me, c, value) => ({ uri: `at://${me}/${c}/${tid()}`, cid: cid(), value })
const list = (n, c, f) => { const me = pick(people), l = Array.from({ length: n }, () => rec(me, c, f())); return { records: l, cursor: l.at(-1).uri.split('/').pop() } }
const grown = (kb, c, f) => { const me = pick(people), l = []; while (JSON.stringify(l).length < kb * 1024) l.push(rec(me, c, f())); return { records: l, cursor: l.at(-1).uri.split('/').pop() } }
const jwt = () => `eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJIUzI1NiJ9.${r(270, b64)}.${r(43, b64)}`
const doc = (d, h) => ({ '@context': ['https://www.w3.org/ns/did/v1', 'https://w3id.org/security/multikey/v1', 'https://w3id.org/security/suites/secp256k1-2019/v1'], id: d, alsoKnownAs: ['at://' + h], verificationMethod: [{ id: d + '#atproto', type: 'Multikey', controller: d, publicKeyMultibase: 'zQ3sh' + r(44, b64.slice(0, 62)) }], service: [{ id: '#atproto_pds', type: 'AtprotoPersonalDataServer', serviceEndpoint: `https://${pick(words)}.us-west.host.bsky.network` }] })
const lang = () => pick(['en', 'en', 'en', 'en', 'ja', 'ja', 'pt', 'de'])
const kinds = {
  session: [200, () => { const d = did(), h = handle(); return { accessJwt: jwt(), refreshJwt: jwt(), did: d, didDoc: doc(d, h), handle: h, email: h.split('.')[0] + '@example.com', emailConfirmed: true, emailAuthFactor: false, active: true } }],
  describe: [200, () => { const d = did(), h = handle(); return { handle: h, did: d, didDoc: doc(d, h), collections: ['app.bsky.actor.profile', 'app.bsky.feed.generator', 'app.bsky.feed.like', 'app.bsky.feed.post', 'app.bsky.feed.repost', 'app.bsky.graph.follow', 'app.bsky.graph.list', 'chat.bsky.actor.declaration'].filter(() => rnd(4)), handleIsCorrect: true } }],
  'record-long': [200, () => { let v; do v = rec(pick(people), 'app.bsky.feed.post', post(lang())); while (JSON.stringify(v).length < 1024); return v }],
  'posts-3': [200, () => { const l = lang(); return list(3, 'app.bsky.feed.post', () => post(l)) }],
  'likes-10': [100, () => list(10, 'app.bsky.feed.like', () => ({ $type: 'app.bsky.feed.like', subject: ref(), createdAt: time() }))],
  'posts-10': [100, () => { const l = lang(); return list(10, 'app.bsky.feed.post', () => post(l)) }],
  'posts-25': [60, () => { const l = lang(); return list(25, 'app.bsky.feed.post', () => post(l)) }],
  'posts-50': [40, () => { const l = lang(); return list(50, 'app.bsky.feed.post', () => post(l)) }],
  'likes-100': [30, () => list(100, 'app.bsky.feed.like', () => ({ $type: 'app.bsky.feed.like', subject: ref(), createdAt: time() }))],
  'posts-100': [30, () => { const l = lang(); return list(100, 'app.bsky.feed.post', () => post(l)) }],
  'blobs-500': [20, () => ({ cids: Array.from({ length: 500 }, raw).sort(), cursor: raw() })],
  'repos-500': [20, () => ({ repos: Array.from({ length: 500 }, () => ({ did: did(), head: cid(), rev: tid(), active: true })), cursor: '1766000000000::' + did() })],
  // Records until there are so many bytes. For speed.sh.
  ...Object.fromEntries([1, 4, 16, 64].flatMap(kb => [
    [`posts-${kb}k`, [40, () => { const l = lang(); return grown(kb, 'app.bsky.feed.post', () => post(l)) }]],
    [`likes-${kb}k`, [40, () => grown(kb, 'app.bsky.feed.like', () => ({ $type: 'app.bsky.feed.like', subject: ref(), createdAt: time() }))]],
  ])),
}
for (const [k, [n, f]] of Object.entries(kinds)) {
  fs.mkdirSync(`${out}/${k}`, { recursive: true })
  let t = 0
  for (let i = 0; i < n; i++) { const j = JSON.stringify(f()); t += Buffer.byteLength(j); fs.writeFileSync(`${out}/${k}/${String(i).padStart(3, 0)}.json`, j) }
  console.log(k.padEnd(12), n, 'files of', Math.round(t / n), 'bytes')
}
