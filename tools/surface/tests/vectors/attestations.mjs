// What the reference says to client attestations, with which an app shows the host of a space who it is. Writes attestations.json.
//
//   node attestations.mjs REFERENCE > attestations.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. Its verifier runs here with a `fetch` that knows the documents below, so nothing goes out. An attestation is
// good for a minute, so none is written down: a time stands as `@60`, a minute from now, and the test makes and signs each anew with the keys 1 and 2, whose private numbers are 32 bytes of that.
import { createECDH, createPrivateKey, sign } from 'node:crypto'
import { join } from 'node:path'

const pds = join(process.argv[2], 'packages')
const { ClientAttestationVerifier } = await import(join(pds, 'pds/dist/client-attestation-verifier.js'))
const { ReplayManager } = await import(join(pds, 'oauth/oauth-provider/dist/verifier.js')).catch(() => import(join(pds, 'oauth/oauth-provider/dist/replay/replay-manager.js')))

const pair = (number) => {
  const d = Buffer.alloc(32, number)
  const curve = createECDH('prime256v1')
  curve.setPrivateKey(d)
  const point = curve.getPublicKey()
  const jwk = { kty: 'EC', crv: 'P-256', x: point.subarray(1, 33).toString('base64url'), y: point.subarray(33).toString('base64url') }
  return { jwk, privateKey: createPrivateKey({ format: 'jwk', key: { ...jwk, d: d.toString('base64url') } }) }
}
const keys = { 1: pair(1), 2: pair(2) }

const ID = 'https://app.zz/client.json'
const KEYS = 'https://app.zz/jwks.json'
const HOST = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#atproto_pds'
const key = (number, kid, more) => ({ ...keys[number].jwk, kid, use: 'sig', alg: 'ES256', ...more })
const paper = (change = {}) => ({
  client_id: ID, scope: 'atproto', redirect_uris: ['https://app.zz/cb'], dpop_bound_access_tokens: true, grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'], application_type: 'web',
  token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', jwks: { keys: [key(1, 'one')] }, ...change,
})
const at = (url, change) => paper({ jwks: undefined, jwks_uri: url, ...change })
const none = { token_endpoint_auth_method: 'none', token_endpoint_auth_signing_alg: undefined }
const HEADER = { alg: 'ES256', typ: 'atproto-client-attestation+jwt', kid: 'one' }
const CLAIMS = { iss: ID, sub: ID, aud: HOST, iat: '@0', exp: '@60', jti: 'an id' }

/** Changes to a right one. `undefined` takes a member out, and `text` stands for the whole. */
const token = ({ header = {}, claims = {}, by = 1, text } = {}) => text !== undefined ? { text } : { header: { ...HEADER, ...header }, claims: { ...CLAIMS, ...claims }, by }
const right = { [ID]: paper() }
const cases = [
  // ---- What an app says of itself
  ['a key in its metadata', right, token()], ['keys at a URL', { [ID]: at(KEYS), [KEYS]: { keys: [key(1, 'one')] } }, token()], ['at another host', { [ID]: at('https://keys.zz/k'), 'https://keys.zz/k': { keys: [key(1, 'one')] } }, token()],
  ['one that signs nothing else', { [ID]: paper(none) }, token()], ['the same, with keys at a URL', { [ID]: at(KEYS, none), [KEYS]: { keys: [key(1, 'one')] } }, token()], ['no keys', { [ID]: paper({ ...none, jwks: undefined }) }, token()],
  ['no metadata', {}, token()], ['metadata that are none', { [ID]: { x: 1 } }, token()], ['nothing where the keys should be', { [ID]: at(KEYS) }, token()], ['something else there', { [ID]: at(KEYS), [KEYS]: { x: 1 } }, token()],
  ['an empty list there', { [ID]: at(KEYS), [KEYS]: { keys: [] } }, token()], ['metadata of another app', { [ID]: paper({ client_id: 'https://other.zz/client.json' }) }, token()],
  // ---- Metadata with which nobody could sign in
  ['no alg for its keys', { [ID]: paper({ token_endpoint_auth_signing_alg: undefined }) }, token()], ['a native app with a key', { [ID]: paper({ application_type: 'native' }) }, token()], ['no scope', { [ID]: at(KEYS, { scope: undefined }), [KEYS]: { keys: [key(1, 'one')] } }, token()],
  ['no proofs', { [ID]: paper({ dpop_bound_access_tokens: undefined }) }, token()], ['a secret', { [ID]: paper({ token_endpoint_auth_method: 'client_secret_basic', token_endpoint_auth_signing_alg: undefined }) }, token()], ['nowhere to go back to', { [ID]: paper({ redirect_uris: undefined }) }, token()],
  // ---- Which key
  ['another key by this name', { [ID]: paper({ jwks: { keys: [key(2, 'one')] } }) }, token()], ['a key by another name', { [ID]: paper({ jwks: { keys: [key(1, 'two')] } }) }, token()], ['two keys', { [ID]: paper({ jwks: { keys: [key(2, 'two'), key(1, 'one')] } }) }, token()],
  ['no name, and one key', right, token({ header: { kid: undefined } })], ['no name, and two keys', { [ID]: paper({ jwks: { keys: [key(2, 'two'), key(1, 'one')] } }) }, token({ header: { kid: undefined } })],
  ['no name, and two keys of which the first is right', { [ID]: paper({ jwks: { keys: [key(1, 'one'), key(2, 'two')] } }) }, token({ header: { kid: undefined } })],
  ['a key for encryption', { [ID]: at(KEYS), [KEYS]: { keys: [key(1, 'one', { use: 'enc' })] } }, token()], ['signed by another', right, token({ by: 2 })],
  // ---- What it says
  ['another host of a space', right, token({ claims: { aud: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb#atproto_pds' } })], ['the DID alone', right, token({ claims: { aud: HOST.split('#')[0] } })], ['several hosts', right, token({ claims: { aud: ['https://x.zz', HOST] } })],
  ['several others', right, token({ claims: { aud: ['https://x.zz'] } })], ['no aud', right, token({ claims: { aud: undefined } })],
  ['expired', right, token({ claims: { iat: '@-120', exp: '@-60' } })], ['no exp', right, token({ claims: { exp: undefined } })], ['exp is a text', right, token({ claims: { exp: 'soon' } })], ['no iat', right, token({ claims: { iat: undefined } })],
  ['good for half an hour', right, token({ claims: { exp: '@1800' } })], ['not good yet', right, token({ claims: { nbf: '@40' } })], ['good since a while', right, token({ claims: { nbf: '@-40' } })],
  ['no jti', right, token({ claims: { jti: undefined } })], ['an empty jti', right, token({ claims: { jti: '' } })], ['jti is a number', right, token({ claims: { jti: 1 } })],
  ['no iss', right, token({ claims: { iss: undefined } })], ['another sub', right, token({ claims: { sub: 'https://other.zz/client.json' } })], ['no sub', right, token({ claims: { sub: undefined } })],
  ['an issuer that is no URL', right, token({ claims: { iss: 'an app', sub: 'an app' } })], ['an issuer that is a DID', right, token({ claims: { iss: 'did:web:app.zz', sub: 'did:web:app.zz' } })], ['http', { 'http://app.zz/client.json': paper({ client_id: 'http://app.zz/client.json' }) }, token({ claims: { iss: 'http://app.zz/client.json', sub: 'http://app.zz/client.json' } })],
  // ---- What it is
  ['another type', right, token({ header: { typ: 'JWT' } })], ['no type', right, token({ header: { typ: undefined } })], ['a delegation', right, token({ header: { typ: 'atproto-space-delegation+jwt' } })], ['no alg', right, token({ header: { alg: undefined } })],
  ['alg none', right, token({ header: { alg: 'none' } })], ['ES384', right, token({ header: { alg: 'ES384' } })], ['ES256K', right, token({ header: { alg: 'ES256K' } })], ['HS256', right, token({ header: { alg: 'HS256' } })], ['crit', right, token({ header: { crit: ['x'], x: 1 } })],
  ['nothing', right, token({ text: '' })], ['a word', right, token({ text: 'x' })], ['two parts', right, token({ text: 'a.b' })], ['four parts', right, token({ text: 'a.b.c.d' })], ['no JSON', right, token({ text: 'eA.eA.eA' })],
]

const write = ({ header, claims, by, text }) => {
  if (text !== undefined) return text
  const now = Math.floor(Date.now() / 1000)
  const timed = Object.fromEntries(Object.entries(claims).map(([name, value]) => [name, /^@-?\d+$/.test(value) ? now + Number(value.slice(1)) : value]))
  const signed = [header, timed].map((part) => Buffer.from(JSON.stringify(part)).toString('base64url')).join('.')
  return `${signed}.${sign('sha256', Buffer.from(signed), { key: keys[by].privateKey, dsaEncoding: 'ieee-p1363' }).toString('base64url')}`
}
const rows = []
for (const [name, documents, attestation] of cases) {
  const seen = new Set()
  const replays = new ReplayManager({ unique: (space, id) => { const one = `${space} ${id}`; const isNew = !seen.has(one); seen.add(one); return isNew } })
  const verifier = new ClientAttestationVerifier(async (request) => documents[request.url] ? Response.json(documents[request.url]) : new Response('no', { status: 404 }), replays)
  const text = write(attestation)
  const says = () => verifier.verify(text, HOST).then((app) => ({ ok: app }), (error) => ({ status: error.statusCode ?? error.type, error: error.customErrorName ?? error.name, message: error.errorMessage ?? error.message }))
  // Once, and the same again
  rows.push([name, documents, attestation, await says(), await says()])
}
console.log(JSON.stringify({ host: HOST, rows }, null, 1))
