// What the reference's DpopManager says to proofs, good and bad. Writes proofs.json.
//
//   node proofs.mjs REFERENCE > proofs.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. The clock stands still at NOW, so the vectors never
// get old. Keys and signatures are random, so each run writes other ones.
import { createHash, generateKeyPairSync, sign } from 'node:crypto'
import { createRequire } from 'node:module'
import { join } from 'node:path'

const NOW = 1_800_000_030_000
const RealDate = Date
globalThis.Date = class extends RealDate {
  constructor(...args) { super(...(args.length ? args : [NOW])) }
  static now() { return NOW }
}

const provider = join(process.argv[2], 'packages/oauth/oauth-provider')
const require = createRequire(join(provider, 'package.json'))
const { DpopManager } = await import(join(provider, 'dist/dpop/dpop-manager.js'))
const { calculateJwkThumbprint } = await import(require.resolve('jose'))

const SECRET = createHash('sha256').update('the nonces of the vectors').digest()
const manager = new DpopManager({ dpopSecret: SECRET })
const nonce = manager.nextNonce()

const pair = (namedCurve) => {
  const { publicKey, privateKey } = generateKeyPairSync('ec', { namedCurve })
  const { d, ...jwk } = privateKey.export({ format: 'jwk' })
  return { jwk: publicKey.export({ format: 'jwk' }), d, privateKey }
}
const ours = pair('P-256')
const other = pair('P-256')
const wide = pair('P-384')

const part = (value) => Buffer.from(typeof value === 'string' ? value : JSON.stringify(value)).toString('base64url')
const ORDER = BigInt('0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551')
const number = (bytes) => BigInt('0x' + bytes.toString('hex'))
const bytes = (value) => Buffer.from(value.toString(16).padStart(64, '0'), 'hex')
/** `s`: 'low', 'high', or 'der' */
const signature = (text, key, s, hash = 'sha256') => {
  if (s === 'der') return sign(hash, Buffer.from(text), key)
  const raw = sign(hash, Buffer.from(text), { key, dsaEncoding: 'ieee-p1363' })
  if (!s) return raw
  const value = number(raw.subarray(32))
  const low = value > ORDER / 2n ? ORDER - value : value
  return Buffer.concat([raw.subarray(0, 32), bytes(s === 'low' ? low : ORDER - low)])
}

const TOKEN = 'an.access.token'
const ath = createHash('sha256').update(TOKEN).digest('base64url')
const seconds = NOW / 1000
const URL_OF = 'https://pds.test/oauth/par'
const HEADER = { typ: 'dpop+jwt', alg: 'ES256', jwk: ours.jwk }
const CLAIMS = { jti: 'one', htm: 'POST', htu: URL_OF, iat: seconds, nonce }

const cases = []
/** Changes to the good proof. `undefined` takes a member out. */
const add = async (name, { header = {}, claims = {}, key = ours, s, hash, method = 'POST', url = URL_OF, token, text, raw } = {}) => {
  const head = { ...HEADER, ...header }
  const body = { ...CLAIMS, ...claims }
  const signed = `${part(raw?.header ?? head)}.${part(raw?.claims ?? body)}`
  let proof = `${signed}.${signature(signed, key.privateKey, s, hash).toString('base64url')}`
  if (text) proof = text(proof)
  let says
  try {
    const { jkt } = await manager.checkProof(method, new URL(url), { dpop: proof }, token)
    says = { ok: jkt }
  } catch (error) {
    says = { error: error.error ?? error.name, message: error.error_description ?? error.message }
  }
  cases.push({ name, proof, method, url, token: token ?? null, says })
}

await add('good')
await add('low s', { s: 'low' })
await add('high s', { s: 'high' })
await add('der', { s: 'der' })
await add('with a token', { claims: { ath }, token: TOKEN })
await add('a type in capitals', { header: { typ: 'DPoP+JWT' } })
await add('a type with application/', { header: { typ: 'application/dpop+jwt' } })
await add('another type', { header: { typ: 'JWT' } })
await add('no type', { header: { typ: undefined } })
await add('alg none', { header: { alg: 'none' } })
await add('alg HS256', { header: { alg: 'HS256' } })
await add('no alg', { header: { alg: undefined } })
await add('ES384', { header: { alg: 'ES384', jwk: wide.jwk }, key: wide, hash: 'sha384' })
await add('no jwk', { header: { jwk: undefined } })
await add('jwk is a text', { header: { jwk: 'x' } })
await add('jwk with the private part', { header: { jwk: { ...ours.jwk, d: ours.d } } })
await add('jwk with more members', { header: { jwk: { ...ours.jwk, kid: 'k', use: 'sig', alg: 'ES256', ext: true, key_ops: ['verify'] } } })
await add('jwk off the curve', { header: { jwk: { ...ours.jwk, y: other.jwk.y } } })
await add('jwk with a short x', { header: { jwk: { ...ours.jwk, x: ours.jwk.x.slice(0, 40) } } })
await add('jwk of another curve', { header: { jwk: { ...ours.jwk, crv: 'secp256k1' } } })
await add('crit', { header: { crit: ['b64'], b64: true } })
await add('signed by another key', { key: other })
await add('another key', { header: { jwk: other.jwk }, key: other })
await add('a changed claim', { text: (proof) => { const [a, , c] = proof.split('.'); return `${a}.${part({ ...CLAIMS, jti: 'two' })}.${c}` } })
await add('no signature', { text: (proof) => proof.replace(/[^.]*$/, '') })
await add('two parts', { text: (proof) => proof.split('.').slice(0, 2).join('.') })
await add('four parts', { text: (proof) => `${proof}.x` })
await add('not a token', { text: () => 'nope' })
await add('claims are a list', { raw: { claims: [1] } })
await add('header is a list', { raw: { header: [1] } })
for (const claim of ['jti', 'htm', 'htu', 'iat', 'nonce']) await add(`no ${claim}`, { claims: { [claim]: undefined } })
for (const claim of ['jti', 'htm', 'htu', 'nonce']) await add(`empty ${claim}`, { claims: { [claim]: '' } })
for (const claim of ['jti', 'htm', 'htu', 'iat', 'nonce']) await add(`${claim} of another type`, { claims: { [claim]: claim === 'iat' ? String(seconds) : 1 } })
await add('htm in small letters', { claims: { htm: 'post' } })
await add('another method', { claims: { htm: 'GET' } })
for (const [name, htu] of [
  ['another host', 'https://elsewhere.test/oauth/par'], ['another path', 'https://pds.test/oauth/token'], ['http', 'http://pds.test/oauth/par'],
  ['host in capitals', 'https://PDS.test/oauth/par'], ['scheme in capitals', 'HTTPS://pds.test/oauth/par'], ['the usual port', 'https://pds.test:443/oauth/par'],
  ['another port', 'https://pds.test:8443/oauth/par'], ['a query', `${URL_OF}?a=b`], ['a fragment', `${URL_OF}#a`], ['a slash in a query', `${URL_OF}?a=/b`],
  ['a slash at the end', `${URL_OF}/`], ['path in capitals', 'https://pds.test/OAuth/par'], ['a name', 'https://a@pds.test/oauth/par'],
  ['our name before an @', 'https://pds.test@elsewhere.test/oauth/par'], ['no path', 'https://pds.test'], ['not a URL', 'nope'], ['a path alone', '/oauth/par'],
  ['a host that starts with ours', 'https://pds.test.elsewhere.test/oauth/par'], ['a dot at the end of the host', 'https://pds.test./oauth/par'],
]) await add(`htu: ${name}`, { claims: { htu } })
for (const age of [-181, -180, -179, 0, 60, 189, 190, 191, 3600]) await add(`${age} s old`, { claims: { iat: seconds - age } })
await add('iat with a fraction', { claims: { iat: seconds + 0.5 } })
await add('ended', { claims: { exp: seconds - 181 } })
await add('ended, within the tolerance', { claims: { exp: seconds - 179 } })
await add('begins later', { claims: { nbf: seconds + 181 } })
await add('begins later, within the tolerance', { claims: { nbf: seconds + 179 } })
await add('exp of another type', { claims: { exp: 'never' } })
await add('another nonce', { claims: { nonce: 'nope' } })
await add('no ath', { token: TOKEN })
await add('another ath', { claims: { ath: 'x' }, token: TOKEN })
await add('ath without a token', { claims: { ath } })
await add('ath with padding', { claims: { ath: `${ath}=` }, token: TOKEN })

const clients = await Promise.all([ours, other].map(async ({ d, jwk }) => ({ d, jwk, thumbprint: await calculateJwkThumbprint(jwk, 'sha256') })))
console.log(`{"now":${NOW},"secret":"${SECRET.toString('hex')}","nonce":"${nonce}","clients":${JSON.stringify(clients)},"cases":[`)
console.log(cases.map((it) => JSON.stringify(it)).join(',\n'))
console.log(']}')
