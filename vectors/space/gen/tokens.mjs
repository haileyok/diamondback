// Delegation tokens, space credentials and client attestations. Texts are hex, or `-` if they are empty. A TOKEN is as it is with `~` in front if it has only base64url and
// dots, and else hex. KIND is delegation, credential or clientAttestation.
//
//   write KIND CURVE SECRET NOW TOKEN FIELDS..          what the reference makes: for a delegation the account and the space, for a credential the space and the holder,
//                                                       and for an attestation the client, the audience and the key's name (`none` without one)
//   parse KIND TOKEN STRICTER ISS SUB JTI HOLDER KID                   what parseSpaceToken reads, for all that it takes. What it refuses is under `verify`
//   verify KIND TOKEN NOW KEY AUD SUB CODE MESSAGE STRICTER            verifySpaceToken at that time, with a key that never changes. AUD and SUB are `none` if nobody asks.
//                                                                      CODE is `ok`, the error's, or `other` for any other exception. An attestation goes
//                                                                      through parseSpaceToken and jose, as in ClientAttestationVerifier, and jose's errors are `other` too
//
// STRICTER is which of our own rules refuses the token too (crates/space/NOTES.md), worked out here from the token and not by our code, or `-`.
import { mock } from 'node:test'
import { pathToFileURL } from 'node:url'
import { createRequire } from 'node:module'
import { NOW, below, line, load, outcome, pick, root, some, text } from './common.mjs'

const { P256Keypair, Secp256k1Keypair, parseDidKey } = await load('crypto/dist/index.js')
const space = await load('space/dist/index.js')
const jose = await import(pathToFileURL(createRequire(`${root}/packages/pds/dist/index.js`).resolve('jose').replace('/cjs/', '/esm/')))

const curves = { k256: Secp256k1Keypair, p256: P256Keypair }
const key = async (curve) => {
  const secret = some(32).toString('hex')
  return { curve, secret, pair: await curves[curve].import(secret) }
}
const [user, authority, client, holder] = [await key('k256'), await key('k256'), await key('p256'), await key('p256')]
const [user2, authority2] = [await key('p256'), await key('p256')]
const at = (now) => mock.timers.setTime(now)
const b64 = (value) => Buffer.from(value).toString('base64url')

const did = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const host = 'did:plc:44ybard66vv44zksje25o7dz'
const where = `at:space/${host}/app.bsky.group/default`
const aud = space.spaceHostAud(host)
const app = 'https://app.example.com/client-metadata.json'

// ---- What the reference makes
for (const now of [NOW, NOW + 999, NOW + 1000, 1000, 0]) {
  at(now)
  for (const [who, whose] of [[user, authority], [user2, authority2]]) {
    line('write', 'delegation', who.curve, who.secret, now, '~' + (await space.createDelegationToken({ iss: did, sub: where, aud, keypair: who.pair })), did, where)
    line('write', 'credential', whose.curve, whose.secret, now, '~' + (await space.createSpaceCredential({ iss: host, sub: where, keyId: holder.pair.did(), keypair: whose.pair })), where, holder.pair.did())
    for (const kid of [undefined, 'key-1', 'ü"\\'])
      line('write', 'clientAttestation', who.curve, who.secret, now, '~' + (await space.createClientAttestation({ clientId: app, aud, kid, keypair: who.pair })), text(app), aud, kid ? text(kid) : 'none')
  }
}

// ---- What it says of others' tokens
const LONGEST = 16 * 1024
const deeper = (value, than) => value !== null && typeof value === 'object' && (than === 0 || Object.values(value).some((it) => deeper(it, than - 1)))
const stricter = (token, kind, now) => {
  if (Buffer.byteLength(token) > LONGEST) return 'long'
  const parts = token.split('.')
  if (parts.some((part) => b64(Buffer.from(part, 'base64url')) !== part)) return 'base64url'
  const read = (part) => {
    const bytes = Buffer.from(part, 'base64url')
    return bytes.subarray(0, 3).equals(Buffer.from([0xef, 0xbb, 0xbf])) ? 'mark' : JSON.parse(bytes.toString())
  }
  let header, claims
  try {
    ;[header, claims] = [read(parts[0]), read(parts[1])]
  } catch {
    return '-'
  }
  if (header === 'mark' || claims === 'mark') return 'mark'
  if (deeper(header, 34) || deeper(claims, 34)) return 'deep'
  if (header?.crit !== undefined) return 'crit'
  if (typeof header?.kid === 'string' && !header.kid.isWellFormed()) return 'text'
  for (const it of [header?.alg, claims?.iss, claims?.sub, claims?.jti, kind === 'credential' && claims?.cnf?.kid]) if (it && (typeof it !== 'string' || !it.isWellFormed())) return 'text'
  if (now !== undefined && kind !== 'credential' && claims?.exp > Math.floor(now / 1000) + 3605) return 'lasts'
  return '-'
}
const verdict = ({ code, message, error }) => (error?.name === 'SpaceTokenError' ? [code, text(message)] : code ? ['other', '-'] : ['ok', '-'])
const plain = (token) => (/^[\w.-]+$/.test(token) ? `~${token}` : text(token))
const parse = async (kind, token) => {
  const { value } = await outcome(() => space.parseSpaceToken(kind, token))
  if (!value) return
  const { header, payload } = value
  if (kind === 'clientAttestation' && [payload.iat, payload.nbf].some((it) => it !== undefined && typeof it !== 'number')) return // jose refuses it
  const show = (it) => (typeof it === 'string' ? text(it) : 'none')
  line('parse', kind, plain(token), stricter(token, kind), ...[payload.iss, payload.sub, payload.jti, payload.cnf?.kid, header.kid].map(show))
}
const jwk = (whose) => {
  const { keyBytes } = parseDidKey(whose)
  return { kty: 'EC', crv: 'P-256', x: b64(keyBytes.subarray(1, 33)), y: b64(keyBytes.subarray(33)), kid: 'key-1', alg: 'ES256', use: 'sig' }
}
const attest = async (token, whose, audience, subject) => {
  const { payload } = space.parseSpaceToken('clientAttestation', token)
  const options = { issuer: payload.iss, subject: subject ?? payload.iss, audience, typ: space.CLIENT_ATTESTATION_TYP, requiredClaims: ['jti', 'exp'] }
  await jose.jwtVerify(token, jose.createLocalJWKSet({ keys: [jwk(whose)] }), options)
}
const verify = async (kind, token, now, whose, audience, subject) => {
  at(now)
  const said = await outcome(() => (kind === 'clientAttestation' ? attest(token, whose, audience, subject) : space.verifySpaceToken(kind, token, { getSigningKey: () => whose, aud: audience, sub: subject })))
  line('verify', kind, plain(token), now, whose || '-', audience ?? 'none', subject ?? 'none', ...verdict(said), stricter(token, kind, now))
}

const S = Math.floor(NOW / 1000)
const q = JSON.stringify
// Members as the text of their JSON, so that numbers can be written in any way and names come twice.
const object = (members) => `{${members.filter(([, value]) => value !== undefined).map(([name, value]) => `${q(name)}:${value}`).join(',')}}`
const good = {
  delegation: { by: user, header: { alg: q('ES256K'), typ: q(space.DELEGATION_TOKEN_TYP), kid: q('#atproto') }, claims: { iss: q(did), sub: q(where), aud: q(aud), iat: `${S}`, exp: `${S + 60}`, jti: q('00ff') } },
  credential: { by: authority, header: { alg: q('ES256K'), typ: q(space.SPACE_CREDENTIAL_TYP), kid: q('#atproto') }, claims: { iss: q(host), sub: q(where), cnf: `{"kid":${q(holder.pair.did())}}`, iat: `${S}`, exp: `${S + 600}`, jti: q('00ff') } },
  clientAttestation: { by: client, header: { alg: q('ES256'), typ: q(space.CLIENT_ATTESTATION_TYP), kid: q('key-1') }, claims: { iss: q(app), sub: q(app), aud: q(aud), iat: `${S}`, exp: `${S + 60}`, jti: q('00ff') } },
}
const sign = async (header, claims, by) => {
  const input = `${b64(header)}.${b64(claims)}`
  return `${input}.${b64(await by.pair.sign(Buffer.from(input)))}`
}
const make = (kind, { header = {}, claims = {}, by } = {}) => {
  const it = good[kind]
  return sign(object(Object.entries({ ...it.header, ...header })), object(Object.entries({ ...it.claims, ...claims })), by ?? it.by)
}
const odd = [undefined, 'null', '""', '0', '-0', '0.0', '1', '1.5', '1e3', '1e999', '-1e999', 'true', 'false', '[]', '{}', '["a"]', '{"kid":"a"}', '"x"', '" "', '"\\ud83d"', '"did:web:x.test"', '"did:web:x.test#y"']
const numbers = [S, S - 1, S + 1, S - 4, S - 5, S - 6, S + 4, S + 5, S + 6, S + 3599, S + 3600, S + 3601, S + 3604, S + 3605, S + 3606, S - 3600, S - 5.5, S + 5.5, S - 4.5, S + 0.25, 0, -5, 1e10, 1e15, 1e17, 1e300, S * 1000].map(String)

for (const kind in good) {
  const { by } = good[kind]
  const all = [await make(kind)]
  for (const name of ['alg', 'typ', 'kid', 'crit', 'jwk']) for (const value of [...odd, '"ES256"', '"es256k"', '"none"', '"HS256"', ...Object.values(good).map(({ header }) => header.typ), '"JWT"', '"at+jwt"', '"application/atproto-space-credential+jwt"', '"ATPROTO-SPACE-CREDENTIAL+JWT"', '"#atproto_kem"']) all.push(await make(kind, { header: { [name]: value } }))
  for (const name of ['iss', 'sub', 'aud', 'exp', 'iat', 'jti', 'cnf', 'nbf']) for (const value of odd) all.push(await make(kind, { claims: { [name]: value } }))
  for (const name of ['exp', 'iat', 'nbf']) for (const value of numbers) all.push(await make(kind, { claims: { [name]: value } }))
  for (const exp of numbers) all.push(await make(kind, { claims: { iat: `${S - 3000}`, exp } }), await make(kind, { claims: { iat: `${S + 5}`, exp } }), await make(kind, { claims: { iat: `${S + 6}`, exp } }))
  for (const value of [`["${aud}"]`, `["x","${aud}"]`, `[["${aud}"]]`, `[1,"${aud}"]`, q(host), q(`${host}#atproto_pds `), q(aud.toUpperCase())]) all.push(await make(kind, { claims: { aud: value } }))
  for (const kid of ['did:key:zDna', 'did:web:x.test', authority.pair.did(), 'DID:web:x.test', 'did:x', '']) all.push(await make(kind, { claims: { cnf: `{"kid":${q(kid)}}` } }))
  all.push(await make(kind, { claims: { cnf: '{"kid":1}' } }), await make(kind, { claims: { cnf: '["kid"]' } }), await make(kind, { claims: { sub: q('at:space/did:web:x.test/app.bsky.group/other') } }))
  // Whole parts
  const [header, claims, signature] = all[0].split('.')
  const [h, c] = [Buffer.from(header, 'base64url').toString(), Buffer.from(claims, 'base64url').toString()]
  for (const value of ['', '{}', '[]', 'null', '1', '"x"', '{', `${h} `, ` ${h}`, `${h}x`, '\ufeff' + h, h.replace('{', '{"typ":"x",'), h.replace(/}$/, ',"typ":"x"}'), h.replace('{', '{"\\u0074yp":"x",'), h.replace(/}$/, `,"x":${'['.repeat(34)}${']'.repeat(34)}}`), h.replace(/}$/, `,"x":${'['.repeat(33)}${']'.repeat(33)}}`)])
    all.push(await sign(value, c, by))
  for (const value of ['', '{}', '[]', 'null', '1', '"x"', '{', `${c} `, ` ${c}`, `${c}x`, '\ufeff' + c, c.replace('{', '{"iss":"x",'), c.replace(/}$/, ',"iss":"did:web:x.test"}'), c.replace(/}$/, ',"exp":1}'), c.replace(/}$/, `,"x":${'['.repeat(33)}${']'.repeat(33)}}`), c.replace(/}$/, `,"x":${'['.repeat(34)}${']'.repeat(34)}}`)])
    all.push(await sign(h, value, by))
  all.push('', '.', '..', '...', 'nope', '!!!.e30.c2ln', 'e30.!!!.c2ln', 'e30.e30.c2ln', `${header}.${claims}`, `${header}.${claims}.`, `.${claims}.${signature}`, `${header}..${signature}`, `${all[0]}.`, `.${all[0]}`, `${all[0]}.${signature}`, `${all[0]}=`, `${all[0]}==`, `${header}=.${claims}.${signature}`,
    `${header}.${claims}=.${signature}`, ` ${all[0]}`, `${all[0]}\n`, `${header} .${claims}.${signature}`, `${header}.${claims}.${signature}AA`, `${header}.${claims}.${signature.slice(0, -2)}`, `${header}.${claims}.${signature.replace(/.$/, (c) => String.fromCharCode(c.charCodeAt(0) + 1))}`,
    await make(kind, { claims: { x: q('x'.repeat(11000)) } }), await make(kind, { claims: { x: q('x'.repeat(13000)) } }))
  // Signatures
  const bytes = Buffer.from(signature, 'base64url')
  const n = by.curve === 'k256' ? 0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141n : 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551n
  const [r, s] = [bytes.subarray(0, 32), bytes.subarray(32)]
  const number = (it) => BigInt(`0x${it.toString('hex')}`)
  const big = (it) => Buffer.from(it.toString(16).padStart(64, '0'), 'hex')
  const der = (it) => (it[0] & 0x80 ? Buffer.concat([Buffer.from([2, 33, 0]), it]) : Buffer.concat([Buffer.from([2, 32]), it]))
  const both = Buffer.concat([der(r), der(s)])
  for (const it of [Buffer.concat([r, big(n - number(s))]), Buffer.concat([Buffer.from([0x30, both.length]), both]), Buffer.concat([s, r]), Buffer.alloc(64), bytes.subarray(1), Buffer.concat([bytes, Buffer.from([0])]), Buffer.concat([Buffer.alloc(32), s]), Buffer.concat([r, big(n)]), some(64), Buffer.concat([bytes.subarray(0, 63), Buffer.from([bytes[63] ^ 1])])])
    all.push(`${header}.${claims}.${b64(it)}`)
  all.push(await make(kind, { by: await key(by.curve) }), await make(kind, { by: await key(by.curve === 'k256' ? 'p256' : 'k256') }))
  for (const token of all) {
    await parse(kind, token)
    await verify(kind, token, NOW, by.pair.did(), below(2) ? aud : undefined, below(2) ? (kind === 'clientAttestation' ? app : where) : undefined)
  }
  for (const value of [`["${aud}"]`, `["x","${aud}"]`, `["x"]`, '[]', `[["${aud}"]]`]) await verify(kind, await make(kind, { claims: { aud: value } }), NOW, by.pair.did(), aud, undefined)
  // Every kind is only that kind.
  for (const other in good) await verify(other, all[0], NOW, by.pair.did(), undefined, undefined)
  const lasts = kind === 'credential' ? 600 : 60
  for (const now of [-6001, -6000, -5001, -5000, -4999, -1, 0, 1, lasts * 1000 - 1, lasts * 1000, lasts * 1000 + 999, lasts * 1000 + 1000, lasts * 1000 + 4999, lasts * 1000 + 5000, lasts * 1000 + 5001, lasts * 1000 + 6000, 1e8]) {
    await verify(kind, all[0], S * 1000 + now, by.pair.did(), undefined, undefined)
  }
  for (const audience of [aud, host, 'did:web:x.test#atproto_pds']) await verify(kind, all[0], NOW, by.pair.did(), audience, undefined)
  for (const subject of [where, app, `${where}/`]) await verify(kind, all[0], NOW, by.pair.did(), undefined, subject)
  for (const whose of [(await key(by.curve)).pair.did(), holder.pair.did(), ...(kind === 'clientAttestation' ? [] : [user.pair.did(), 'did:key:zDna', 'x'])]) await verify(kind, all[0], NOW, whose, undefined, undefined)
}
await verify('clientAttestation', await make('clientAttestation', { header: { kid: '"key-2"' } }), NOW, client.pair.did(), aud, undefined)
