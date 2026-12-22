// Requests with a space credential. Texts are hex, `-` if they are empty, and `none` for a header that isn't there.
//
//   sign SECRET AUTHORIZATION AUDIENCE INPUT SIGNATURE                     createSpaceSigHeaders
//   use HOLDER AUTHORIZATION AUDIENCE INPUT SIGNATURE CODE MESSAGE         verifyCredentialSig. CODE is `ok`, the error's, or `other` for any other exception
//   key TEXT VERDICT                                                      isP256DidKey: 1 or 0
import { createRequire } from 'node:module'
import { below, damaged, line, load, outcome, pick, require, some, text } from './common.mjs'

const { P256Keypair, Secp256k1Keypair, bytesToMultibase } = await load('crypto/dist/index.js')
const space = await load('space/dist/index.js')
const { p256 } = createRequire(require.resolve('@atproto/crypto'))('@noble/curves/p256')

const secrets = Array.from({ length: 4 }, () => some(32).toString('hex'))
const keys = await Promise.all(secrets.map((secret) => P256Keypair.import(secret)))
const k256 = await Secp256k1Keypair.import(some(32))
const token = `${some(60).toString('base64url')}.${some(200).toString('base64url')}.${some(64).toString('base64url')}`
const authorizations = [`Atproto-Space-Credential ${token}`, `atproto-space-credential ${token}`, 'x']
const audiences = ['did:plc:ewvi7nxzyoun6zhxrhs64oiz', 'did:web:alice.example.com']

const right = []
for (const [i, key] of keys.entries())
  for (const authorization of authorizations)
    for (const audience of audiences) {
      const { headers } = await space.createSpaceSigHeaders({ authorization, audience, keypair: key })
      line('sign', secrets[i], text(authorization), text(audience), text(headers['signature-input']), text(headers.signature))
      right.push({ key, authorization, audience, input: headers['signature-input'], signature: headers.signature })
    }

const say = (it) => (it === undefined ? 'none' : text(it))
const check = async ({ key, holder = key.did(), authorization, audience, input, signature }) => {
  const { code, message, error } = await outcome(() =>
    space.verifyCredentialSig({ authorization, 'atproto-space-audience': audience, 'signature-input': input, signature }, holder),
  )
  line('use', holder || '-', say(authorization), say(audience), say(input), say(signature), ...(error?.name === 'SpaceSignatureError' ? [code, text(message)] : code ? ['other', '-'] : ['ok', '-']))
}
const COVERED = '("authorization" "atproto-space-audience")'
const TAG = 'tag="atproto-space-credential"'
// The holder signs with parameters of its own, and perhaps not what it says.
const again = async (it, list, { lines, label = 'sig', change = (bytes) => bytes } = {}) => {
  const base = [...(lines ?? [`"authorization": ${it.authorization}`, `"atproto-space-audience": ${it.audience}`]), `"@signature-params": ${list}`].join('\n')
  const bytes = change(Buffer.from(await it.key.sign(Buffer.from(base))))
  return { ...it, input: `${label}=${list}`, signature: `${label}=:${bytes.toString('base64')}:` }
}
const n = p256.CURVE.n
const number = (it) => BigInt(`0x${it.toString('hex')}`)
const big = (it) => Buffer.from(it.toString(16).padStart(64, '0'), 'hex')
const der = (it) => Buffer.from(p256.Signature.fromCompact(it).toDERRawBytes())
for (const it of right.slice(0, 5)) {
  const base64 = it.signature.slice(5, -1)
  const bytes = Buffer.from(base64, 'base64')
  const list = `${COVERED};${TAG}`
  const other = keys.find((key) => key !== it.key)
  for (const that of [
    it, { ...it, authorization: undefined }, { ...it, audience: undefined }, { ...it, input: undefined }, { ...it, signature: undefined }, { ...it, authorization: '' }, { ...it, audience: '' }, { ...it, input: '' }, { ...it, signature: '' },
    { ...it, authorization: `${it.authorization}x` }, { ...it, authorization: it.authorization.toUpperCase() }, { ...it, authorization: ` ${it.authorization}\t` }, { ...it, audience: `${it.audience} ` }, { ...it, audience: 'did:web:other.test' }, { ...it, audience: it.audience.toUpperCase() }, { ...it, authorization: ' ' },
    { ...it, holder: other.did() }, { ...it, holder: k256.did() }, { ...it, holder: 'did:web:x.test' }, { ...it, holder: `${it.key.did()}x` }, { ...it, holder: 'did:key:z' }, { ...it, key: other },
    { ...it, signature: it.signature.replace(base64, bytes.subarray(1).toString('base64')) }, { ...it, signature: it.signature.replace(base64, Buffer.concat([bytes, bytes.subarray(0, 1)]).toString('base64')) }, { ...it, signature: it.signature.replace(base64, der(bytes).toString('base64')) },
    { ...it, signature: it.signature.replace('==:', ':') }, { ...it, signature: it.signature.replace('==:', '=:') }, { ...it, signature: it.signature.replace('==:', '===:') }, { ...it, signature: it.signature.replace(/.==:/, (c) => `${String.fromCharCode(c.charCodeAt(0) + 1)}==:`) }, { ...it, signature: it.signature.replace(base64, base64.replaceAll('+', '-').replaceAll('/', '_')) },
    { ...it, signature: it.signature.replace(base64, `=${base64}`) }, { ...it, signature: `${it.signature};x` }, { ...it, signature: it.signature.replace(base64, '') }, { ...it, signature: it.signature.replaceAll(':', '"') }, { ...it, signature: it.signature.replace('sig=', 'other=') }, { ...it, signature: `other=:AAAA:, ${it.signature}` },
    { ...it, signature: `sig=:AAAA:, ${it.signature}` }, { ...it, signature: `${it.signature}, sig=:AAAA:` }, { ...it, signature: `sig=(:${base64}:)` }, { ...it, input: `sig=${list}, b=${list}` }, { ...it, input: `sig=${list}, sig=${list}` }, { ...it, input: `sig=1, sig=${list}` }, { ...it, input: `sig=${list}, sig=1` }, { ...it, input: `b=("x");tag="b", sig=${list}` },
    { ...it, input: `sig=${COVERED}` }, { ...it, input: `sig="x";${TAG}` }, { ...it, input: `sig;${TAG}` }, { ...it, input: list }, { ...it, input: `sig=${list};` }, { ...it, input: `sig= ${list}` }, { ...it, input: `sig=${COVERED}; ${TAG}` }, { ...it, input: `sig=${COVERED} ;${TAG}` }, { ...it, input: `sig=(  "authorization"   "atproto-space-audience"  );  ${TAG}` },
    await again(it, `${COVERED};${TAG}`, { label: '*a-b_c.1' }), await again(it, `${COVERED};${TAG};alg="ecdsa-p256-sha256"`), await again(it, `${COVERED};${TAG};alg=ecdsa-p256-sha256`), await again(it, `${COVERED};${TAG};alg="ES256"`), await again(it, `${COVERED};${TAG};alg="ecdsa-p256-sha256";alg="x"`), await again(it, `${COVERED};${TAG};alg`),
    await again(it, `${COVERED};${TAG};keyid="${it.key.did()}"`), await again(it, `${COVERED};keyid="${it.key.did()}";${TAG}`), await again(it, `${COVERED};${TAG};keyid="${other.did()}"`), await again(it, `${COVERED};${TAG};keyid="holder"`), await again(it, `${COVERED};${TAG};keyid=holder`),
    await again(it, `${COVERED};${TAG};created=1700000000;expires=1;nonce="a\\"b\\\\";x=?0;y;z=-1.25;w=:YWI=:;v=a/b:c`), await again(it, `${COVERED};created=-1;${TAG}`), await again(it, `${COVERED};created=007;${TAG}`), await again(it, `${COVERED};a=1;a=2;${TAG}`), await again(it, `${COVERED};a=2;${TAG}`).then((that) => ({ ...that, input: that.input.replace('a=2', 'a=1').concat(';a=2') })),
    await again(it, `${COVERED};tag="atproto-space-commit"`), await again(it, `${COVERED};tag=atproto-space-credential`), await again(it, `${COVERED};tag="Atproto-Space-Credential"`),
    await again(it, `("atproto-space-audience" "authorization");${TAG}`, { lines: [`"atproto-space-audience": ${it.audience}`, `"authorization": ${it.authorization}`] }), await again(it, `("authorization");${TAG}`, { lines: [`"authorization": ${it.authorization}`] }), await again(it, `();${TAG}`, { lines: [] }),
    await again(it, `("authorization" "atproto-space-audience" "@method");${TAG}`, { lines: [`"authorization": ${it.authorization}`, `"atproto-space-audience": ${it.audience}`, '"@method": GET'] }), await again(it, `("authorization";sf "atproto-space-audience");${TAG}`), await again(it, `(authorization atproto-space-audience);${TAG}`), await again(it, `("Authorization" "atproto-space-audience");${TAG}`),
    await again(it, list, { lines: [`"authorization": ${it.authorization}`] }), await again(it, list, { lines: [`"authorization": ${it.authorization} `, `"atproto-space-audience": ${it.audience}`] }), await again(it, list, { lines: [`authorization: ${it.authorization}`, `atproto-space-audience: ${it.audience}`] }),
    await again(it, list, { change: (it) => Buffer.concat([it.subarray(0, 32), big(n - number(it.subarray(32)))]) }), await again(it, list, { change: (it) => Buffer.concat([it.subarray(32), it.subarray(0, 32)]) }), await again(it, list, { change: (it) => Buffer.concat([it.subarray(0, 32), Buffer.alloc(32)]) }), await again(it, list, { change: (it) => Buffer.concat([Buffer.alloc(32), it.subarray(32)]) }),
    await again(it, list, { change: () => some(64) }), await again(it, list, { change: () => Buffer.alloc(64) }), await again(it, list, { change: (it) => Buffer.concat([it.subarray(0, 32), big(n)]) }), await again(it, list, { change: der }),
  ])
    await check(that)
}
for (let i = 0; i < 700; i++) {
  const it = pick(right)
  const which = pick(['input', 'signature', 'input', 'signature', 'audience'])
  await check({ ...it, [which]: damaged(it[which]) })
}

const wrong = [k256.did(), 'did:key:z', 'did:key:zDna', 'did:web:x.test', '', 'x', keys[0].did().slice(8), `${keys[0].did()}#a`, keys[0].did().toUpperCase(), ` ${keys[0].did()}`, `did:key:${bytesToMultibase(Buffer.concat([Buffer.from([0x80, 0x24]), some(33)]), 'base58btc')}`, `did:key:${bytesToMultibase(Buffer.concat([Buffer.from([0x80, 0x24, 5]), some(32)]), 'base58btc')}`]
for (const it of [...keys.map((key) => key.did()), ...wrong]) line('key', text(it), space.isP256DidKey(it) ? 1 : 0)
