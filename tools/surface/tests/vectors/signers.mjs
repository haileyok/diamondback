// What the reference says to apps that sign with a key of their own: to their metadata, to the lists of their keys, and to what they sign.
// Writes signers.json.
//
//   node signers.mjs REFERENCE > signers.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. The clock stands still at NOW, so the vectors never
// get old. Its provider runs here with a store that forgets, and with a `fetch` that knows the documents below and nothing else, so nothing goes
// out. Keys and signatures are random, so each run writes other ones.
import { generateKeyPairSync, sign } from 'node:crypto'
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
const { OAuthProvider, Keyset } = await import(join(provider, 'dist/oauth-provider.js'))
const { buildErrorPayload, buildErrorStatus } = await import(join(provider, 'dist/errors/error-parser.js'))
const { oauthClientCredentialsSchema } = await import(require.resolve('@atproto/oauth-types'))
const { calculateJwkThumbprint } = await import(require.resolve('jose'))

const documents = new Map()
const forgets = new Proxy({}, { get: (_, name) => (name === 'then' || name === 'findClient' ? undefined : async () => null) })
const seen = new Set()
const server = new OAuthProvider({
  issuer: 'https://pds.test',
  keyset: new Keyset([]),
  store: forgets,
  replayStore: { unique: async (space, id) => { const key = `${space} ${id}`; const isNew = !seen.has(key); seen.add(key); return isNew } },
  dpopSecret: Buffer.alloc(32, 1),
  clientMetadataCache: { get: () => undefined, set: () => {}, del: () => {} },
  clientJwksCache: { get: () => undefined, set: () => {}, del: () => {} },
  safeFetch: async (request) => {
    const url = typeof request === 'string' ? request : request.url
    if (!documents.has(url)) throw new TypeError('fetch failed')
    const { status = 200, type = 'application/json', body } = documents.get(url)
    return new Response(body, { status, headers: type ? { 'content-type': type } : {} })
  },
})

const pair = (kind, options) => {
  const { publicKey, privateKey } = generateKeyPairSync(kind, options)
  return { jwk: publicKey.export({ format: 'jwk' }), d: privateKey.export({ format: 'jwk' }).d, privateKey }
}
const ours = pair('ec', { namedCurve: 'P-256' })
const other = pair('ec', { namedCurve: 'P-256' })
const wide = pair('ec', { namedCurve: 'P-384' })
const koblitz = pair('ec', { namedCurve: 'secp256k1' })
const rsa = pair('rsa', { modulusLength: 2048 })
const edwards = pair('ed25519')

const ID = 'https://app.zz/client.json'
const KEYS = 'https://app.zz/jwks.json'
const KEY = { ...ours.jwk, kid: 'one', use: 'sig', alg: 'ES256' }
const BASE = {
  client_id: ID, scope: 'atproto', redirect_uris: ['https://app.zz/cb'], dpop_bound_access_tokens: true, grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'],
  token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', jwks: { keys: [KEY] },
}
const but = (change) => JSON.parse(JSON.stringify({ ...BASE, ...change }))

const part = (value) => Buffer.from(typeof value === 'string' ? value : JSON.stringify(value)).toString('base64url')
const seconds = NOW / 1000
const TYPE = 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer'
let count = 0
/** Changes to a right one. `undefined` takes a member out. */
const assertion = ({ header = {}, claims = {}, key = ours, hash = 'sha256', text, raw } = {}) => {
  const head = { alg: 'ES256', kid: 'one', ...header }
  const body = { iss: ID, sub: ID, aud: 'https://pds.test', jti: `number ${count++}`, iat: seconds, ...claims }
  const signed = `${part(raw?.header ?? head)}.${part(raw?.claims ?? body)}`
  const signature = key.privateKey.asymmetricKeyType === 'ec' ? sign(hash, Buffer.from(signed), { key: key.privateKey, dsaEncoding: 'ieee-p1363' }) : sign(hash, Buffer.from(signed), key.privateKey)
  const done = `${signed}.${signature.toString('base64url')}`
  return text ? text(done) : done
}

/** As the reference's handler does it for each of its endpoints. `proof`: the thumbprint of the key that made the DPoP proof. */
const says = async (sent, proof = 'the key') => {
  try {
    const credentials = await oauthClientCredentialsSchema.parseAsync(sent, { path: ['body'] }).catch((error) => {
      throw Object.assign(new TypeError('Client credentials missing'), { cause: error })
    })
    const { clientAuth } = await server.authenticateClient(credentials, { jkt: proof, jti: 'x', htm: 'POST', htu: 'x' })
    return { ok: clientAuth.jkt ?? clientAuth.method }
  } catch (error) {
    const { error: name, error_description: message } = buildErrorPayload(error)
    return { status: buildErrorStatus(error), error: name, message }
  }
}
const good = () => ({ client_id: ID, client_assertion_type: TYPE, client_assertion: assertion() })

// ---- What an app says of its keys

const at = (jwks_uri) => but({ jwks: undefined, jwks_uri })
const papers = [
  ['with its key', but({})], ['with a URL', at(KEYS)], ['with neither', but({ jwks: undefined })], ['with both', but({ jwks_uri: KEYS })],
  ['no alg', but({ token_endpoint_auth_signing_alg: undefined })], ['alg none', but({ token_endpoint_auth_signing_alg: 'none' })], ['RS256', but({ token_endpoint_auth_signing_alg: 'RS256' })], ['alg of another type', but({ token_endpoint_auth_signing_alg: 1 })],
  ['no key', but({ jwks: { keys: [] } })], ['no list', but({ jwks: {} })], ['a list alone', but({ jwks: [KEY] })], ['keys is a text', but({ jwks: { keys: 'x' } })],
  ['only a key without a kid', but({ jwks: { keys: [{ ...KEY, kid: undefined }] } })], ['only a private key', but({ jwks: { keys: [{ ...KEY, d: ours.d }] } })], ['only a key for RS256', but({ jwks: { keys: [{ ...rsa.jwk, kid: 'one' }] } })],
  ['http', at('http://app.zz/jwks.json')], ['another host', at('https://keys.zz/jwks.json')], ['an address', at('https://127.0.0.1/jwks.json')],
  ['a port', at('https://app.zz:8443/jwks.json')], ['no path', at('https://app.zz')], ['a query', at('https://app.zz/jwks.json?x=y')],
  ['jwks_uri is a number', at(1)], ['jwks_uri is no URL', at('nope')], ['a name in it', at('https://a@app.zz/jwks.json')],
  ['none with an alg', but({ token_endpoint_auth_method: 'none', jwks: undefined })], ['none with a key', but({ token_endpoint_auth_method: 'none', token_endpoint_auth_signing_alg: undefined })],
  ['a native one', but({ application_type: 'native' })],
]
const metadata = []
for (const [name, document] of papers) {
  documents.clear()
  documents.set(ID, { body: JSON.stringify(document) })
  if (document.jwks_uri) documents.set(document.jwks_uri, { body: JSON.stringify({ keys: [KEY] }) })
  metadata.push([name, document, await says(good())])
}

// ---- Lists of keys. The app signs with its own, and says that it is `one` where nothing else stands here.

const sets = [
  ['its key', { keys: [KEY] }], ['others beside it', { keys: [{ ...other.jwk, kid: 'two' }, KEY, { ...rsa.jwk, kid: 'three' }] }], ['no use, no alg', { keys: [{ ...ours.jwk, kid: 'one' }] }],
  ['for encryption', { keys: [{ ...ours.jwk, kid: 'one', use: 'enc' }] }], ['another use', { keys: [{ ...KEY, use: 'x' }] }], ['use of another type', { keys: [{ ...KEY, use: 1 }] }],
  ['another alg', { keys: [{ ...KEY, alg: 'ES384' }] }], ['another case', { keys: [{ ...KEY, alg: 'es256' }] }], ['verify', { keys: [{ ...KEY, key_ops: ['verify'] }] }], ['verify alone', { keys: [{ ...KEY, use: undefined, key_ops: ['verify'] }] }],
  ['sign', { keys: [{ ...KEY, key_ops: ['sign'] }] }], ['sign and verify', { keys: [{ ...KEY, key_ops: ['sign', 'verify'] }] }], ['nothing', { keys: [{ ...KEY, key_ops: [] }] }], ['encrypt', { keys: [{ ...KEY, use: undefined, key_ops: ['encrypt'] }] }],
  // As the reference's client library writes a key without `use`
  ['as its library writes it', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['verify', 'encrypt', 'wrapKey'] }] }], ['the same with a use', { keys: [{ ...KEY, key_ops: ['verify', 'encrypt', 'wrapKey'] }] }],
  ['encrypt and wrapKey', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['encrypt', 'wrapKey'] }] }], ['verify and something else', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['verify', 'x'] }] }],
  ['sign and verify without a use', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['verify', 'sign'] }] }], ['verify twice', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['verify', 'verify'] }] }],
  ['encrypt twice', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['encrypt', 'verify', 'encrypt'] }] }], ['wrapKey twice', { keys: [{ ...ours.jwk, kid: 'one', key_ops: ['wrapKey', 'verify', 'wrapKey'] }] }],
  ['key_ops is a text', { keys: [{ ...KEY, key_ops: 'verify' }] }], ['no kid', { keys: [{ ...KEY, kid: undefined }] }], ['an empty kid', { keys: [{ ...KEY, kid: '' }] }], ['an empty kid in both', { keys: [{ ...KEY, kid: '' }] }, { kid: '' }], ['kid is a number', { keys: [{ ...KEY, kid: 1 }] }], ['another kid', { keys: [{ ...KEY, kid: 'two' }] }],
  ['with its private part', { keys: [{ ...KEY, d: ours.d }] }], ['another key by this name', { keys: [{ ...KEY, ...other.jwk }] }], ['twice', { keys: [KEY, KEY] }], ['two by this name', { keys: [{ ...KEY, ...other.jwk }, KEY] }],
  ['one of the two is for encryption', { keys: [{ ...other.jwk, kid: 'one', use: 'enc' }, KEY] }], ['one of the two is another kind', { keys: [{ ...rsa.jwk, kid: 'one' }, KEY] }],
  ['off its curve', { keys: [{ ...KEY, y: other.jwk.y }] }], ['another curve', { keys: [{ ...koblitz.jwk, kid: 'one' }] }], ['no y', { keys: [{ ...KEY, y: undefined }] }],
  ['with rubbish', { keys: [1, null, 'x', {}, [], KEY] }], ['revoked', { keys: [{ ...KEY, revoked: { revoked_at: seconds - 1 } }] }], ['with more members', { keys: [{ ...KEY, x5t: 'x', exp: seconds - 1 }], more: 1 }],
  ['none', { keys: [] }], ['a list', [KEY]], ['no keys', {}], ['keys is a text', { keys: 'x' }],
]
const lists = []
for (const [name, set, header] of sets) {
  documents.clear()
  documents.set(ID, { body: JSON.stringify(at(KEYS)) })
  documents.set(KEYS, { body: JSON.stringify(set) })
  const sent = { ...good(), client_assertion: assertion({ header }) }
  lists.push([name, JSON.parse(JSON.stringify(set)), sent.client_assertion, await says(sent)])
}

// ---- Answers from where the keys are

const set = JSON.stringify({ keys: [KEY] })
const answers = []
for (const [name, answer] of [
  ['as it should be', { body: set }], ['404', { status: 404, body: set }], ['201', { status: 201, body: set }], ['no type', { type: null, body: new TextEncoder().encode(set) }], ['jwk-set+json', { type: 'application/jwk-set+json', body: set }],
  ['a charset', { type: 'application/json; charset=utf-8', body: set }], ['a text', { type: 'text/plain', body: set }], ['no JSON', { body: '<html>' }], ['nothing there', null],
]) {
  documents.clear()
  documents.set(ID, { body: JSON.stringify(at(KEYS)) })
  if (answer) documents.set(KEYS, answer)
  const sent = answer && { status: answer.status ?? 200, type: answer.type === undefined ? 'application/json' : answer.type, body: typeof answer.body === 'string' ? answer.body : set }
  answers.push([name, sent, await says(good())])
}

// ---- What an app signs

documents.clear()
const keys = [KEY, { ...other.jwk, kid: 'two' }, { ...wide.jwk, kid: 'wide' }, { ...rsa.jwk, kid: 'rsa' }, { ...edwards.jwk, kid: 'edwards' }]
documents.set(ID, { body: JSON.stringify(but({ jwks: { keys } })) })
const cases = []
const add = async (name, change = {}, sent = {}, proof) => {
  const all = JSON.parse(JSON.stringify({ client_id: ID, client_assertion_type: TYPE, client_assertion: assertion(change), ...sent }))
  cases.push([name, all, proof ?? null, await says(all, proof)])
}
await add('good')
await add('with a type', { header: { typ: 'JWT' } })
await add('another type', { header: { typ: 'dpop+jwt' } })
await add('its other key', { header: { kid: 'two' }, key: other })
await add('the key of another name', { header: { kid: 'two' } })
await add('signed by another key', { key: other })
await add('no kid', { header: { kid: undefined } })
await add('an empty kid', { header: { kid: '' } })
await add('kid is a number', { header: { kid: 1 } })
await add('a kid that nobody has', { header: { kid: 'three' } })
await add('its key in the header', { header: { kid: 'three', jwk: other.jwk }, key: other })
await add('alg none', { header: { alg: 'none' } })
await add('alg none without a signature', { header: { alg: 'none' }, text: (one) => one.replace(/[^.]*$/, '') })
await add('alg HS256', { header: { alg: 'HS256' } })
await add('no alg', { header: { alg: undefined } })
await add('ES384', { header: { alg: 'ES384', kid: 'wide' }, key: wide, hash: 'sha384' })
await add('RS256', { header: { alg: 'RS256', kid: 'rsa' }, key: rsa })
await add('EdDSA', { header: { alg: 'EdDSA', kid: 'edwards' }, key: edwards, hash: null })
await add('crit', { header: { crit: ['b64'], b64: true } })
for (const claim of ['iss', 'sub', 'aud', 'jti', 'iat']) await add(`no ${claim}`, { claims: { [claim]: undefined } })
for (const claim of ['iss', 'sub', 'aud', 'jti']) await add(`empty ${claim}`, { claims: { [claim]: '' } })
for (const claim of ['iss', 'sub', 'aud', 'jti']) await add(`${claim} is a number`, { claims: { [claim]: 1 } })
for (const claim of ['iss', 'sub']) await add(`another ${claim}`, { claims: { [claim]: 'https://other.zz/client.json' } })
for (const claim of ['iss', 'sub']) await add(`${claim} is a list`, { claims: { [claim]: [ID] } })
for (const [name, aud] of [
  ['another server', 'https://other.test'], ['the endpoint', 'https://pds.test/oauth/token'], ['a slash at the end', 'https://pds.test/'], ['capitals', 'https://PDS.test'], ['http', 'http://pds.test'],
  ['a list', ['https://pds.test']], ['a list with others', ['https://other.test', 'https://pds.test']], ['a list of others', ['https://other.test']], ['an empty list', []], ['a list with a number', [1, 'https://pds.test']],
]) await add(`aud: ${name}`, { claims: { aud } })
for (const age of [-31, -30, -29, -1, 0, 59, 60, 61, 89, 90, 91, 3600]) await add(`${age} s old`, { claims: { iat: seconds - age } })
await add('iat is a text', { claims: { iat: String(seconds) } })
await add('iat with a fraction', { claims: { iat: seconds - 0.5 } })
for (const left of [-31, -30, -29, -1, 0, 1, 60, 3600]) await add(`ends in ${left} s`, { claims: { exp: seconds + left } })
await add('exp is a text', { claims: { exp: String(seconds + 60) } })
for (const wait of [-1, 0, 1, 29, 30, 31]) await add(`begins in ${wait} s`, { claims: { nbf: seconds + wait } })
await add('nbf is a text', { claims: { nbf: String(seconds) } })
await add('a long jti', { claims: { jti: 'x'.repeat(256) } })
await add('a longer jti', { claims: { jti: 'x'.repeat(257) } })
await add('a changed claim', { text: (one) => { const [a, b, c] = one.split('.'); return `${a}.${part({ ...JSON.parse(Buffer.from(b, 'base64url')), jti: 'changed' })}.${c}` } })
await add('two parts', { text: (one) => one.split('.').slice(0, 2).join('.') })
await add('four parts', { text: (one) => `${one}.x` })
await add('not a token', { text: () => 'nope' })
await add('claims are a list', { raw: { claims: [1] } })
await add('header is a list', { raw: { header: [1] } })
await add('no assertion', {}, { client_assertion: undefined, client_assertion_type: undefined })
await add('no assertion, but its type', {}, { client_assertion: undefined })
await add('no type of it', {}, { client_assertion_type: undefined })
await add('another type of it', {}, { client_assertion_type: 'urn:ietf:params:oauth:client-assertion-type:saml2-bearer' })
await add('the key of the proof', {}, {}, await calculateJwkThumbprint(ours.jwk, 'sha256'))
await add('once', { claims: { jti: 'the same' } })
await add('twice', { claims: { jti: 'the same' } })

const known = await Promise.all([ours, other].map(async ({ d, jwk }) => ({ d, jwk, thumbprint: await calculateJwkThumbprint(jwk, 'sha256') })))
const rows = (all) => `[\n${all.map((it) => JSON.stringify(it)).join(',\n')}\n]`
console.log(`{"now":${NOW},"keys":${JSON.stringify(known)},"set":${JSON.stringify({ keys })},\n"metadata":${rows(metadata)},\n"lists":${rows(lists)},\n"answers":${rows(answers)},\n"cases":${rows(cases)}}`)
