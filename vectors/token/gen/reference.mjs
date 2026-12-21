// Makes vectors with the reference's own code: a built checkout of bluesky-social/atproto, which this only reads.
//
//   node reference.mjs ATPROTO > ../reference.txt
//   node reference.mjs ATPROTO check < what our side signed        fails on any token that the reference refuses or reads otherwise
//
// Made with 941254a16eff3521541b00235d0fce711bdf7b22 (jose 5.1.3, @noble/curves 1.8.0) and node 24.22.3.
//
// Every field is hex, or `-` if it is empty, but for the first, the verdicts, reasons and labels. The clock stands still at NOW.
//
//   sign-hs KEY HEADER CLAIMS TOKEN                                what the reference signs
//   sign-service CURVE SECRET CLAIMS TOKEN
//   verify-hs KEY TOKEN VERDICT STRICTER HEADER CLAIMS LABEL       jose.jwtVerify with no options. VERDICT is `ok` or the error's code
//   verify-service DID_KEY TOKEN VERDICT STRICTER HEADER CLAIMS LABEL      verifyJwt with no audience and no method
//   verify-signed KEY TOKEN VERDICT STRICTER HEADER CLAIMS LABEL   jose.jwtVerify with a P-256 key, of which KEY is `04 x y`
//   type HEADER NAME VERDICT                                       jose's option `typ`
//   expiry-hs JSON NOW_MS VERDICT                                  the claims {"exp":JSON} at that time
//   expiry-service JSON NOW_MS VERDICT
//
// HEADER and CLAIMS are what the reference read, as JSON.stringify writes it, and `-` if somebody refuses the token. STRICTER is which of
// our own rules refuses the token (see crates/token/NOTES.md), worked out here from the token and not by our code, or `-`.
import { createHash, createHmac, webcrypto } from 'node:crypto'
import { createRequire } from 'node:module'
import { mock } from 'node:test'
import { pathToFileURL } from 'node:url'

const [root, mode] = process.argv.slice(2)
const NOW = 1797615505000
mock.timers.enable({ apis: ['Date'], now: NOW })

const load = (path) => import(pathToFileURL(`${root}/packages/${path}`))
const crypto = await load('crypto/dist/index.js')
const { createServiceJwt, verifyJwt } = await load('xrpc-server/dist/auth.js')
const { createAccessToken, createRefreshToken } = await load('pds/dist/account-manager/helpers/auth.js')
const { createSecretKeyObject } = await load('pds/dist/auth-verifier.js')
const { AuthScope } = await load('pds/dist/auth-scope.js')
const jose = await import(pathToFileURL(createRequire(`${root}/packages/pds/dist/index.js`).resolve('jose').replace('/cjs/', '/esm/')))
const require = createRequire(`${root}/packages/crypto/dist/index.js`)
const { secp256k1 } = require('@noble/curves/secp256k1')
const { p256 } = require('@noble/curves/p256')

// Bytes that look random and are the same in each run.
let counter = 0
const some = (n) => {
  let out = Buffer.alloc(0)
  while (out.length < n) out = Buffer.concat([out, createHash('sha256').update(`diamondback token ${counter++}`).digest()])
  return out.subarray(0, n)
}
// The reference draws a `jti` with this.
webcrypto.getRandomValues = (array) => (array.set(some(array.length)), array)
const below = (n) => some(4).readUInt32BE() % n
const hex = (bytes) => (bytes.length ? Buffer.from(bytes).toString('hex') : '-')
const text = (value) => hex(Buffer.from(value, 'utf8'))
const b64 = (value) => Buffer.from(typeof value === 'string' || Buffer.isBuffer(value) ? value : JSON.stringify(value)).toString('base64url')
const from64 = (part) => Buffer.from(part, 'base64url')
const curves = {
  k256: { noble: secp256k1, Keypair: crypto.Secp256k1Keypair, alg: 'ES256K' },
  p256: { noble: p256, Keypair: crypto.P256Keypair, alg: 'ES256' },
}
const did = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const pds = 'did:web:pds.test'

// ---- Why we are stricter

const LONGEST = 16 * 1024
const DEEPEST = 34
const is_deeper = (value, than) =>
  value !== null && typeof value === 'object' && (than === 0 || Object.values(value).some((it) => is_deeper(it, than - 1)))
const stricter = (token, algorithms, is_service) => {
  if (Buffer.byteLength(token) > LONGEST) return 'long'
  const parts = token.split('.')
  if (parts.some((part) => Buffer.from(part, 'base64url').toString('base64url') !== part)) return 'base64url'
  const read = (part) => {
    try {
      const bytes = from64(part)
      return bytes.subarray(0, 3).equals(Buffer.from([0xef, 0xbb, 0xbf])) ? 'mark' : JSON.parse(bytes.toString())
    } catch {
      return null
    }
  }
  const [header, claims] = [read(parts[0]), read(parts[1] ?? '')]
  if (header === 'mark' || claims === 'mark') return 'byte-order-mark'
  if (is_deeper(header, DEEPEST) || is_deeper(claims, DEEPEST)) return 'deep'
  if (header?.crit !== undefined) return 'crit'
  if (!algorithms.includes(header?.alg)) return 'alg'
  if (is_service && typeof header.typ === 'string') {
    const typ = header.typ.toLowerCase().replace(/^application\//, '')
    if (['at+jwt', 'refresh+jwt', 'dpop+jwt'].includes(typ)) return 'typ'
  }
  return '-'
}

// ---- What the reference says

const code_of = (error) => error.customErrorName ?? error.code ?? error.name

const ask_hs = async (key, token) => {
  try {
    const { protectedHeader, payload } = await jose.jwtVerify(token, createSecretKeyObject(key))
    return ['ok', protectedHeader, payload]
  } catch (error) {
    return [code_of(error)]
  }
}

const ask_service = async (did_key, token) => {
  try {
    const claims = await verifyJwt(token, null, null, async () => did_key)
    return ['ok', JSON.parse(from64(token.split('.')[0]).toString()), claims]
  } catch (error) {
    return [code_of(error)]
  }
}

const say = (kind, key, token, [verdict, header, claims], algorithms, label) => {
  const why = verdict === 'ok' ? stricter(token, algorithms, kind === 'verify-service') : '-'
  const json = (value) => (verdict === 'ok' && why === '-' ? text(JSON.stringify(value)) : '-')
  console.log(kind, text(key), text(token), verdict, why, json(header), json(claims), label.replaceAll(' ', '_'))
}
const hs = async (key, token, label) => say('verify-hs', key, token, await ask_hs(key, token), ['HS256'], label)
const service = async (did_key, token, label) => {
  const { jwtAlg } = crypto.parseDidKey(did_key)
  say('verify-service', did_key, token, await ask_service(did_key, token), [jwtAlg], label)
}

// ---- Texts that both kinds of token are tried with

const replaced = (json, from, to) => {
  if (!json.includes(from)) throw new Error(`no ${from} in ${json}`)
  return json.replace(from, to)
}

// Headers, as text, given the right algorithm's name.
const headers = (typ, alg) => {
  const good = JSON.stringify({ typ, alg })
  return [
    ['alg none', JSON.stringify({ typ, alg: 'none' })],
    ['alg None', JSON.stringify({ typ, alg: 'None' })],
    ['alg NONE', JSON.stringify({ typ, alg: 'NONE' })],
    ['alg HS256', JSON.stringify({ typ, alg: 'HS256' })],
    ['alg HS384', JSON.stringify({ typ, alg: 'HS384' })],
    ['alg HS512', JSON.stringify({ typ, alg: 'HS512' })],
    ['alg ES256', JSON.stringify({ typ, alg: 'ES256' })],
    ['alg ES256K', JSON.stringify({ typ, alg: 'ES256K' })],
    ['alg RS256', JSON.stringify({ typ, alg: 'RS256' })],
    ['alg in lower case', JSON.stringify({ typ, alg: alg.toLowerCase() })],
    ['alg with a space behind', JSON.stringify({ typ, alg: `${alg} ` })],
    ['alg with a space in front', JSON.stringify({ typ, alg: ` ${alg}` })],
    ['alg with a zero byte', JSON.stringify({ typ, alg: `${alg}\0` })],
    ['alg empty', JSON.stringify({ typ, alg: '' })],
    ['no alg', JSON.stringify({ typ })],
    ['alg null', JSON.stringify({ typ, alg: null })],
    ['alg a number', JSON.stringify({ typ, alg: 256 })],
    ['alg in a list', JSON.stringify({ typ, alg: [alg] })],
    ['alg in an object', JSON.stringify({ typ, alg: { alg } })],
    ['alg with half of a pair', replaced(good, `"${alg}"`, `"${alg}\\ud83d"`)],
    ['alg twice, the right one last', replaced(good, '"alg"', '"alg":"none","alg"')],
    ['alg twice, the right one first', replaced(good, '}', ',"alg":"none"}')],
    ['alg twice, the second name escaped', replaced(good, '}', ',"\\u0061lg":"none"}')],
    ['alg escaped', replaced(good, '"alg"', '"\\u0061\\u006c\\u0067"')],
    ["alg's value escaped", replaced(good, `"${alg}"`, `"\\u00${alg.charCodeAt(0).toString(16)}${alg.slice(1)}"`)],
    ['Alg with a capital', replaced(good, '"alg"', '"Alg"')],
    ['alg in __proto__', JSON.stringify({ typ }).replace('}', `,"__proto__":{"alg":"${alg}"}}`)],
    ['a __proto__ beside alg', replaced(good, '}', ',"__proto__":{"alg":"none"}}')],
    ['crit unknown', JSON.stringify({ typ, alg, crit: ['x'], x: 1 })],
    ['crit b64, which is true', JSON.stringify({ typ, alg, crit: ['b64'], b64: true })],
    ['crit b64, which is false', JSON.stringify({ typ, alg, crit: ['b64'], b64: false })],
    ['crit empty', JSON.stringify({ typ, alg, crit: [] })],
    ['crit null', JSON.stringify({ typ, alg, crit: null })],
    ['b64 false without crit', JSON.stringify({ typ, alg, b64: false })],
    ['a jwk of the attacker', JSON.stringify({ typ, alg, jwk: { kty: 'oct', k: b64('attacker') } })],
    ['a jku and a kid', JSON.stringify({ typ, alg, jku: 'http://evil.test/keys', kid: '../../dev/null' })],
    ['spaces in the header', ` { "typ" : "${typ}" ,\r\n\t"alg" : "${alg}" } `],
    ['more members', JSON.stringify({ alg, typ, kid: 'a', n: 1.5, l: [1, null, true], o: { a: {} } })],
    ['no typ', JSON.stringify({ alg })],
    ['typ a number', JSON.stringify({ typ: 5, alg })],
    ['typ in capitals', JSON.stringify({ typ: typ.toUpperCase(), alg })],
    ['typ JOSE', JSON.stringify({ typ: 'JOSE', alg })],
    ['header a list', '["alg"]'],
    ['header null', 'null'],
    ['header a text', '"HS256"'],
    ['header a number', '7'],
    ['header empty', ''],
    ['header not JSON', '{"alg":'],
    ['header with something behind', `${good}x`],
    ['header in single quotes', good.replaceAll('"', "'")],
    ['header with a comma too many', replaced(good, '}', ',}')],
    ['header with a comment', `/**/${good}`],
    ['header with a byte order mark', `\ufeff${good}`],
    ['header not UTF-8', Buffer.concat([Buffer.from(good.slice(0, -1)), Buffer.from(',"a":"'), Buffer.from([0xff, 0xc3]), Buffer.from('"}')])],
    ['header 34 deep', replaced(good, '}', `,"a":${'['.repeat(33)}${']'.repeat(33)}}`)],
    ['header 35 deep', replaced(good, '}', `,"a":${'['.repeat(34)}${']'.repeat(34)}}`)],
  ]
}

// Claims, as text, given an object that is fine.
const claim_texts = (claims) => {
  const good = JSON.stringify(claims)
  const [first] = Object.keys(claims)
  const more = (what) => replaced(good.slice(0, -1) + `,${what}}`, what, what)
  return [
    ['claims empty', '{}'],
    ['claims a list', '[]'],
    ['claims in a list', `[${good}]`],
    ['claims null', 'null'],
    ['claims a text', '"claims"'],
    ['claims a number', '5'],
    ['claims true', 'true'],
    ['claims nothing', ''],
    ['claims a space', ' '],
    ['claims cut short', good.slice(0, -1)],
    ['claims with something behind', `${good}{}`],
    ['claims with a zero byte behind', `${good}\0`],
    ['claims with a byte order mark', `\ufeff${good}`],
    ['claims with spaces', ` ${good}\n`],
    ['claims not UTF-8', Buffer.concat([Buffer.from(good.slice(0, -1)), Buffer.from(',"a":"'), Buffer.from([0x80, 0xed, 0xa0, 0x80]), Buffer.from('"}')])],
    ['a claim twice', `{"${first}":"first",${good.slice(1)}`],
    ['a claim twice, the wrong one last', more(`"${first}":"last"`)],
    ['a claim twice, the second name escaped', more(`"\\u00${first.charCodeAt(0).toString(16)}${first.slice(1)}":"last"`)],
    ['claims in __proto__', `{"__proto__":${good}}`],
    ['a claim called __proto__', more('"__proto__":{"admin":true}')],
    ['a claim that is an index', more('"0":"zero"')],
    ['a claim with half of a pair', more('"a":"\\ud83d"')],
    ['a claim name with half of a pair', more('"a\\ud83d":1')],
    ['a claim with a zero byte', more('"a":"x\\u0000y"')],
    ['large numbers', more('"a":9007199254740993,"b":1e999,"c":-0,"d":1e-400,"e":123456789012345678901234567890,"f":0.1')],
    ['claims 34 deep', more(`"a":${'['.repeat(33)}${']'.repeat(33)}`)],
    ['claims 35 deep', more(`"a":${'['.repeat(34)}${']'.repeat(34)}`)],
    ['claims 34 objects deep', more(`"a":${'{"a":'.repeat(32)}{}${'}'.repeat(32)}`)],
    ['claims 4000 deep', more(`"a":${'['.repeat(4000)}${']'.repeat(4000)}`)],
  ]
}

const other_last_bits = (part, by) => {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_'
  return part.slice(0, -1) + alphabet[alphabet.indexOf(part.at(-1)) + by]
}
const is_open = (part) => part.length % 4 !== 0

// Ways to write one part, where only the first is right.
const spellings = (part) => {
  const middle = part.length >> 1
  const cut = (what) => part.slice(0, middle) + what + part.slice(middle)
  return [
    ['padded', part + '='.repeat(-part.length & 3 || 4)],
    ['one = behind', `${part}=`],
    ['a = in the middle', cut('=')],
    ['the other alphabet', Buffer.from(part, 'base64url').toString('base64').replaceAll('=', '')],
    ['a line end behind', `${part}\n`],
    ['a space in front', ` ${part}`],
    ['a line end in the middle', cut('\r\n')],
    ['a tab in the middle', cut('\t')],
    ['a star in the middle', cut('*')],
    ['a zero byte in the middle', cut('\0')],
    ['a letter with an accent in the middle', cut('é')],
    ['a percent escape in the middle', cut('%2D')],
    ['one character more', `${part}A`],
    ['one character less', part.slice(0, -1)],
    ...(is_open(part) ? [['other spare bits', other_last_bits(part, 1)]] : []),
  ]
}

// Whole texts made of a good token, without the key.
const texts = (token) => {
  const [h, c, s] = token.split('.')
  return [
    ['empty', ''],
    ['one dot', '.'],
    ['two dots', '..'],
    ['three dots', '...'],
    ['10000 dots', '.'.repeat(10000)],
    ['one part', h],
    ['two parts', `${h}.${c}`],
    ['two parts and a dot', `${h}.${c}.`],
    ['four parts', `${token}.${s}`],
    ['four parts, the last empty', `${token}.`],
    ['four parts, the first empty', `.${token}`],
    ['five parts', `${h}.${c}.${s}.${c}.${s}`],
    ['a dot more in the middle', `${h}..${c}.${s}`],
    ['a dot more before the signature', `${h}.${c}..${s}`],
    ['no header', `.${c}.${s}`],
    ['no claims', `${h}..${s}`],
    ['header and claims swapped', `${c}.${h}.${s}`],
    ['two tokens', `${token}${token}`],
    ['Bearer in front', `Bearer ${token}`],
    ['a space in front', ` ${token}`],
    ['a space behind', `${token} `],
    ['a line end behind', `${token}\n`],
    ['a zero byte behind', `${token}\0`],
    ['other dots', token.replaceAll('.', '\u3002')],
    ['dots escaped', token.replaceAll('.', '%2E')],
    ...spellings(h).map(([label, part]) => [`header: ${label}`, `${part}.${c}.${s}`]),
    ...spellings(c).map(([label, part]) => [`claims: ${label}`, `${h}.${part}.${s}`]),
    ...spellings(s).map(([label, part]) => [`signature: ${label}`, `${h}.${c}.${part}`]),
  ]
}

// Any token with some characters changed, taken out, put in or said twice.
const mangled = (token) => {
  let out = token
  for (let left = 1 + below(3); left > 0; left--) {
    const at = below(out.length + 1)
    const c = 'AZaz09-_.=+/ \n*'[below(15)]
    out = [
      () => out.slice(0, at) + c + out.slice(at),
      () => out.slice(0, at) + out.slice(at + 1 + below(3)),
      () => out.slice(0, at) + c + out.slice(at + 1),
      () => out.slice(0, at) + out.slice(Math.max(0, at - 1 - below(4))),
    ][below(4)]()
  }
  return out
}

// JSON that is an object more often than not, with names that matter.
const any_json = (names, left = 3) => {
  const kinds = [
    () => String(below(3)), () => '1e999', () => '9007199254740993', () => 'null', () => 'true', () => 'false', () => '""',
    () => `"${names[below(names.length)]}"`, () => '9999999999', () => `"${did}"`, () => '"9999999999"',
  ]
  if (left === 0) return kinds[below(kinds.length)]()
  if (below(8) === 0) return `[${any_json(names, left - 1)}]`
  if (left < 3 && below(3)) return kinds[below(kinds.length)]()
  const members = []
  for (let i = below(6); i > 0; i--) members.push(`"${names[below(names.length)]}":${any_json(names, left - 1)}`)
  return `{${members.join(',')}}`
}

// ---- Session tokens

const session = async () => {
  const mac = (key, signed, hash = 'sha256') => `${signed}.${createHmac(hash, Buffer.from(key)).update(signed).digest('base64url')}`
  const keys = ['a secret', some(32).toString('hex'), 'x'.repeat(63), 'x'.repeat(64), 'x'.repeat(65), 'y'.repeat(200), 'sécret 🦋', '0']
  for (const [place, key] of keys.entries()) {
    const jwtKey = createSecretKeyObject(key)
    const made = []
    for (const scope of Object.values(AuthScope)) made.push(await createAccessToken({ did, jwtKey, serviceDid: pds, scope }))
    made.push(await createRefreshToken({ did, jwtKey, serviceDid: pds, jti: some(32).toString('base64') }))
    made.push(await createRefreshToken({ did, jwtKey, serviceDid: pds, jti: 'a+b/c==' }))
    for (const token of made) {
      const [header, claims] = token.split('.').map(from64)
      console.log('sign-hs', text(key), hex(header), hex(claims), text(token))
      await hs(key, token, 'good')
    }
    const [token] = made
    const [h, c, s] = token.split('.')
    for (const [label, wrong] of [['a longer key', `${key}x`], ['a shorter key', key.slice(0, -1) || 'z'], ['another key', 'another'], ['a key with a zero byte', `${key}\0`]]) {
      await hs(wrong, token, label)
    }
    if (place > 0) continue

    const claims = JSON.parse(from64(c))
    for (const [label, header] of headers('at+jwt', 'HS256')) {
      const signed = `${b64(header)}.${c}`
      await hs(key, mac(key, signed), `${label}, signed`)
      await hs(key, `${signed}.${s}`, `${label}, with a signature for something else`)
      await hs(key, `${signed}.`, `${label}, without a signature`)
    }
    for (const [label, body] of claim_texts(claims)) await hs(key, mac(key, `${h}.${b64(body)}`), `${label}, signed`)
    await hs(key, `${h}.${b64({ ...claims, sub: 'did:plc:other' })}.${s}`, 'other claims')
    for (const [label, whole] of texts(token)) await hs(key, whole, label)
    for (const [name, part, whole] of [['header', h, (it) => `${it}.${c}`], ['claims', c, (it) => `${h}.${it}`]]) {
      for (const [label, it] of spellings(part)) await hs(key, mac(key, whole(it)), `${name}: ${label}, signed`)
    }
    for (const [hash, alg] of [['sha384', 'HS384'], ['sha512', 'HS512']]) {
      await hs(key, mac(key, `${b64({ typ: 'at+jwt', alg })}.${c}`, hash), `${alg}, signed so`)
      await hs(key, mac(key, `${h}.${c}`, hash), `HS256, signed as ${alg}`)
    }

    // The public key as the secret: anybody has it.
    const { noble, Keypair, alg } = curves.k256
    const pair = await Keypair.import(some(32))
    for (const [label, known] of [['a public key', pair.did()], ["a public key's bytes", Buffer.from(pair.publicKeyBytes())], ['nothing', '']]) {
      await hs(key, mac(known, `${h}.${c}`), `signed with ${label}`)
    }
    const by_curve = `${b64({ typ: 'at+jwt', alg })}.${c}`
    await hs(key, `${by_curve}.${b64(Buffer.from(await pair.sign(Buffer.from(by_curve))))}`, 'signed with ES256K')

    const right = from64(s)
    for (const length of [0, 1, 16, 20, 31]) await hs(key, `${h}.${c}.${b64(right.subarray(0, length))}`, `signature cut to ${length} bytes`)
    for (const extra of [1, 16, 32]) await hs(key, `${h}.${c}.${b64(Buffer.concat([right, Buffer.alloc(extra)]))}`, `signature with ${extra} zero bytes behind`)
    await hs(key, `${h}.${c}.${b64(Buffer.concat([Buffer.alloc(1), right]))}`, 'signature with a zero byte in front')
    await hs(key, `${h}.${c}.${b64(Buffer.alloc(32))}`, 'signature of zeros')
    for (let bit = 0; bit < 256; bit += 3) {
      const flipped = Buffer.from(right)
      flipped[bit >> 3] ^= 1 << (bit & 7)
      await hs(key, `${h}.${c}.${b64(flipped)}`, 'signature with one bit off')
    }

    const sized = (length) => {
      const around = mac(key, `${h}.${b64({ ...claims, a: '' })}`).length
      for (let count = Math.floor(((length - around) * 3) / 4) - 4; ; count++) {
        const token = mac(key, `${h}.${b64({ ...claims, a: 'a'.repeat(count) })}`)
        if (token.length >= length) return token
      }
    }
    for (const length of [LONGEST - 1, LONGEST, LONGEST + 1, LONGEST + 1000]) await hs(key, sized(length), `${sized(length).length} characters`)
    await hs(key, mac(key, `${h}.${b64(`{"a":[${'1,'.repeat(5900)}1]}`)}`), '5901 numbers')
    await hs(key, `${h}.${c}.${'A'.repeat(20000)}`, 'a signature of 20000 characters')

    for (let i = 0; i < 1200; i++) await hs(key, mangled(made[i % made.length]), 'mangled')
    for (let i = 0; i < 700; i++) {
      const [header, body] = mangled(`${h}.${c}`).split('.')
      await hs(key, mac(key, `${header}.${body ?? ''}`), 'mangled, and then signed')
    }
    for (let i = 0; i < 700; i++) {
      const header = any_json(['alg', 'alg', 'typ', 'crit', 'b64', 'HS256', 'HS256', 'none'])
      const body = below(2) ? JSON.stringify({ sub: did }) : any_json(['sub', 'sub', 'aud', 'scope', 'x'])
      await hs(key, mac(key, `${b64(below(2) ? header : header.replace(/}$/, `${header === '{}' ? '' : ','}"alg":"HS256"}`))}.${b64(body)}`), 'any JSON, signed')
    }
  }

  const names = ['at+jwt', 'refresh+jwt']
  const typs = ['at+jwt', 'refresh+jwt', 'AT+JWT', 'At+Jwt', 'application/at+jwt', 'APPLICATION/AT+JWT', 'application/application/at+jwt',
    'application/', 'application', 'application/refresh+jwt', 'applicationsat+jwt', 'twelve bytesat+jwt', 'applicatio\u0144at+jwt', 'text/at+jwt', ' at+jwt', 'at+jwt ', 'at+jwt;v=1', 'JWT', 'jwt', '', 'at jwt', 'refresh+at+jwt',
    'dpop+jwt', 'at+jwt\0', 'at+j\u212at', 5, null, ['at+jwt'], { 'at+jwt': 1 }, true, undefined]
  for (const name of names) {
    for (const typ of typs) {
      const header = JSON.stringify({ typ, alg: 'HS256' })
      let verdict = 'ok'
      try {
        await jose.jwtVerify(mac('k', `${b64(header)}.${b64('{}')}`), createSecretKeyObject('k'), { typ: name })
      } catch (error) {
        verdict = code_of(error)
      }
      console.log('type', text(header), text(name), verdict)
    }
  }
}

// ---- Service tokens

const service_tokens = async () => {
  for (const [name, { noble, Keypair, alg }] of Object.entries(curves)) {
    const opposite = curves[name === 'k256' ? 'p256' : 'k256']
    const n = noble.CURVE.n
    for (let i = 0; i < 12; i++) {
      const secret = some(32)
      const pair = await Keypair.import(secret, { exportable: true })
      const key = pair.did()
      const aud = i % 2 ? 'did:web:api.bsky.app#bsky_appview' : 'did:web:video.test'
      const token = await createServiceJwt({ iss: i % 4 ? did : `${did}#atproto_labeler`, aud, lxm: i % 3 ? 'app.bsky.feed.getTimeline' : null, keypair: pair, exp: 9999999999 })
      const [h, c, s] = token.split('.')
      console.log('sign-service', name, hex(secret), hex(from64(c)), text(token))
      await service(key, token, 'good')
      if (i >= 2) continue

      const claims = JSON.parse(from64(c))
      const sign = async (signed) => `${signed}.${b64(Buffer.from(await pair.sign(Buffer.from(signed))))}`
      const { r, s: low } = noble.Signature.fromCompact(from64(s))
      const signature = (a, b) => new noble.Signature(a, b)
      const der = (it) => Buffer.from(it.toDERRawBytes())
      const pair_of = (a, b) => Buffer.from(a.toString(16).padStart(64, '0') + b.toString(16).padStart(64, '0'), 'hex')
      for (const [label, bytes] of [
        ['high s', pair_of(r, n - low)],
        ['high s in DER', der(signature(r, n - low))],
        ['low s in DER', der(signature(r, low))],
        ['r and s swapped', pair_of(low, r)],
        ['r and s 0', pair_of(0n, 0n)],
        ['r 0', pair_of(0n, low)],
        ['s 0', pair_of(r, 0n)],
        ['r the order', pair_of(n, low)],
        ['s the order', pair_of(r, n)],
        ['s with the order added', r + n < 1n << 256n ? pair_of(r, low + n < 1n << 256n ? low + n : n) : pair_of(r, n)],
        ['r and s 1', pair_of(1n, 1n)],
        ['r and s 0 in DER', Buffer.from([0x30, 6, 2, 1, 0, 2, 1, 0])],
        ['an empty DER', Buffer.from([0x30, 0])],
        ['DER and a byte', Buffer.concat([der(signature(r, low)), Buffer.alloc(1)])],
        ['a recovery byte in front', Buffer.concat([Buffer.from([27]), pair_of(r, low)])],
        ['a recovery byte behind', Buffer.concat([pair_of(r, low), Buffer.from([0])])],
        ['63 bytes', pair_of(r, low).subarray(0, 63)],
        ['32 bytes', pair_of(r, low).subarray(0, 32)],
        ['no bytes', Buffer.alloc(0)],
        ['twice', Buffer.concat([pair_of(r, low), pair_of(r, low)])],
        ['an HMAC with the did:key', createHmac('sha256', key).update(`${h}.${c}`).digest()],
      ]) {
        await service(key, `${h}.${c}.${b64(bytes)}`, `signature: ${label}`)
      }
      for (let bit = 0; bit < 512; bit += 13) {
        const flipped = from64(s)
        flipped[bit >> 3] ^= 1 << (bit & 7)
        await service(key, `${h}.${c}.${b64(flipped)}`, 'signature with one bit off')
      }

      // The public key as the secret: anybody has it.
      const hashed = `${b64({ typ: 'JWT', alg: 'HS256' })}.${c}`
      for (const [label, known] of [['did:key', key], ["key's bytes", Buffer.from(pair.publicKeyBytes())], ["key's 65 bytes", Buffer.from(noble.ProjectivePoint.fromHex(pair.publicKeyBytes()).toRawBytes(false))]]) {
        await service(key, `${hashed}.${createHmac('sha256', known).update(hashed).digest('base64url')}`, `HS256 with the ${label} as the secret`)
      }

      for (const [label, header] of headers('JWT', alg)) {
        const signed = `${b64(header)}.${c}`
        await service(key, await sign(signed), `${label}, signed`)
        await service(key, `${signed}.${s}`, `${label}, with a signature for something else`)
        await service(key, `${signed}.`, `${label}, without a signature`)
      }
      for (const typ of ['at+jwt', 'refresh+jwt', 'dpop+jwt', 'AT+JWT', 'application/at+jwt', 'Refresh+JWT', 'application/dpop+jwt', 'jwt', 'at+jwt2', '']) {
        await service(key, await sign(`${b64({ typ, alg })}.${c}`), `typ ${typ}, signed`)
      }
      for (const [label, body] of claim_texts(claims)) await service(key, await sign(`${h}.${b64(body)}`), `${label}, signed`)
      const full = { iss: did, aud: 'x', exp: 9999999999 }
      const claimed = [
        ['the least', full], ['no iss', { ...full, iss: undefined }], ['no aud', { ...full, aud: undefined }], ['no exp', { ...full, exp: undefined }],
        ['iss empty', { ...full, iss: '' }], ['iss a list', { ...full, iss: [did] }], ['iss null', { ...full, iss: null }], ['iss a number', { ...full, iss: 5 }],
        ['iss no DID', { ...full, iss: 'alice.test' }], ['iss with a service', { ...full, iss: `${did}#x` }],
        ['aud empty', { ...full, aud: '' }], ['aud a list', { ...full, aud: ['x'] }], ['aud null', { ...full, aud: null }], ['aud a number', { ...full, aud: 0 }],
        ['exp a text', { ...full, exp: '9999999999' }], ['exp null', { ...full, exp: null }], ['exp true', { ...full, exp: true }], ['exp a list', { ...full, exp: [9999999999] }],
        ['exp with a fraction', { ...full, exp: 9999999999.5 }],
        ...['lxm', 'nonce'].flatMap((claim) => [null, 0, false, '', 1, true, [], ['a'], {}, 'a', -1].map((value) => [`${claim} ${JSON.stringify(value)}`, { ...full, [claim]: value }])),
      ]
      for (const [label, body] of claimed) await service(key, await sign(`${h}.${b64(body)}`), label)
      const body = JSON.stringify(full)
      for (const [label, json] of [
        ['exp 1e999', body.replace('9999999999', '1e999')], ['exp 2 ^ 53 + 1', body.replace('9999999999', '9007199254740993')],
        ['exp 1e10', body.replace('9999999999', '1e10')], ['exp 9999999999.0', body.replace('9999999999', '9999999999.0')],
        ['exp with a plus', body.replace('9999999999', '+9999999999')], ['exp with a leading zero', body.replace('9999999999', '09999999999')], ['exp in hex', body.replace('9999999999', '0xffffffff')],
        ['lxm -0', body.replace('}', ',"lxm":-0}')], ['lxm 0.0', body.replace('}', ',"lxm":0.0}')], ['lxm 1e-999', body.replace('}', ',"lxm":1e-999}')], ['lxm 0e5', body.replace('}', ',"lxm":0e5}')],
        ['iss with half of a pair', body.replace(did, `${did}\\ud83d`)], ['aud with half of a pair', body.replace('"x"', '"x\\ud83d"')],
        ['lxm with half of a pair', body.replace('}', ',"lxm":"\\ud83d"}')], ['nonce with half of a pair', body.replace('}', ',"nonce":"\\ud83d"}')],
      ]) {
        await service(key, await sign(`${h}.${b64(json)}`), label)
      }
      await service(key, `${h}.${b64({ ...claims, aud: 'did:web:evil.test' })}.${s}`, 'other claims')
      await service((await Keypair.import(some(32))).did(), token, 'another key')
      await service((await opposite.Keypair.import(some(32))).did(), token, 'a key of the other curve')
      const other = await opposite.Keypair.import(some(32))
      for (const [label, named] of [['its own', opposite.alg], ["the token's", alg]]) {
        const signed = `${b64({ typ: 'JWT', alg: named })}.${c}`
        await service(key, `${signed}.${b64(Buffer.from(await other.sign(Buffer.from(signed))))}`, `signed on the other curve, alg ${label}`)
      }
      for (const [label, whole] of texts(token)) await service(key, whole, label)
      for (const [part_name, part, whole] of [['header', h, (it) => `${it}.${c}`], ['claims', c, (it) => `${h}.${it}`]]) {
        for (const [label, it] of spellings(part)) await service(key, await sign(whole(it)), `${part_name}: ${label}, signed`)
      }
      await service(key, await sign(`${h}.${b64({ ...claims, a: 'a'.repeat(LONGEST) })}`), 'a very long token')
      for (let j = 0; j < 250; j++) await service(key, mangled(token), 'mangled')
      for (let j = 0; j < 150; j++) {
        const [header, body] = mangled(`${h}.${c}`).split('.')
        await service(key, await sign(`${header}.${body ?? ''}`), 'mangled, and then signed')
      }
      for (let j = 0; j < 300; j++) {
        const header = below(2) ? { typ: 'JWT', alg } : any_json(['alg', 'typ', 'crit', alg, 'none', 'at+jwt'])
        const body = any_json(['iss', 'aud', 'exp', 'lxm', 'nonce', 'x'])
        const whole = below(4) ? body.replace(/^{/, `{"iss":"${did}","aud":"x","exp":9999999999${body === '{}' ? '' : ','}`) : body
        await service(key, await sign(`${b64(header)}.${b64(whole)}`), 'any JSON, signed')
      }
    }
  }
}

// ---- The clock

const expiry = async () => {
  const pair = await curves.k256.Keypair.import(some(32))
  const now = NOW / 1000
  const jsons = [String(now), String(now - 1), String(now + 1), `${now}.0`, `${now}.25`, `${now}.5`, `${now}.999`, `${now - 1}.999`, '0', '-0', '-1', '-1e999', '1e999', '1e10', '1.797615505e9',
    '1.797615506e9', '1e-5', '9007199254740991', '9007199254740993', '9007199254740.991', '9007199254740.993', '1e16', '1e300', '18446744073709551616', '18446744073709551.616', `"${now + 1}"`, '""', 'null', 'true', 'false', '[]', `[${now + 1}]`, '{}', '"Infinity"']
  for (const json of jsons) {
    for (const ms of [0, 250, 499, 500, 501, 999, 1000]) {
      mock.timers.setTime(NOW + ms)
      const at = NOW + ms
      const signed = `${b64({ alg: 'HS256' })}.${b64(`{"exp":${json}}`)}`
      const [verdict] = await ask_hs('k', `${signed}.${createHmac('sha256', 'k').update(signed).digest('base64url')}`)
      console.log('expiry-hs', text(json), at, verdict)
      const body = `${b64({ alg: 'ES256K' })}.${b64(`{"iss":"${did}","aud":"x","exp":${json}}`)}`
      const [said] = await ask_service(pair.did(), `${body}.${b64(Buffer.from(await pair.sign(Buffer.from(body))))}`)
      console.log('expiry-service', text(json), at, said)
    }
  }
  mock.timers.setTime(NOW)
}

// ---- A token for something else, sent as a service token. `typ` is looked at before the claims, which these don't have.

const other_types = async () => {
  for (const { Keypair, alg } of Object.values(curves)) {
    const pair = await Keypair.import(some(32))
    const jwtKey = createSecretKeyObject('a secret')
    const sign = async (signed) => `${signed}.${b64(Buffer.from(await pair.sign(Buffer.from(signed))))}`
    const them = { did, jwtKey, serviceDid: pds }
    await service(pair.did(), await createAccessToken({ ...them, scope: AuthScope.Access }), 'an access token')
    await service(pair.did(), await createRefreshToken({ ...them, jti: 'a+b/c==' }), 'a refresh token')
    const proof = { jti: 'a', htm: 'GET', htu: 'https://pds.test/xrpc/_health', iat: NOW / 1000 }
    await service(pair.did(), await sign(`${b64({ typ: 'dpop+jwt', alg })}.${b64(proof)}`), 'a DPoP proof')
    for (const [typ, name] of [['at+jwt', 'an access token'], ['JWT', 'a JWT'], ['AT+JWT', 'an access token in capitals']]) {
      for (const [label, body] of [['with no claims', '{}'], ['with a list for claims', '[]'], ['with claims cut short', '{"iss":'], ['with nothing for claims', '']]) {
        await service(pair.did(), await sign(`${b64({ typ, alg })}.${b64(body)}`), `${name} ${label}`)
      }
    }
    await service(pair.did(), await sign(`${b64({ typ: 'at+jwt' })}.${b64('{}')}`), 'an access token without alg')
  }
}

// ---- A token of an OAuth client's, such as a DPoP proof, as jose checks it

const signed_tokens = async () => {
  const { noble, alg } = curves.p256
  const n = noble.CURVE.n
  const bytes_of = (x) => Buffer.from(x.toString(16).padStart(64, '0'), 'hex')
  const pair = () => {
    const secret = some(32)
    const sec1 = Buffer.from(noble.getPublicKey(secret, false))
    const jwk = { kty: 'EC', x: b64(sec1.subarray(1, 33)), y: b64(sec1.subarray(33)), crv: 'P-256' }
    const raw = (signed) => noble.sign(createHash('sha256').update(signed).digest(), secret, { lowS: false })
    return { sec1, jwk, raw, sign: (signed) => `${signed}.${b64(Buffer.from(raw(signed).toCompactRawBytes()))}` }
  }
  const signed = async ({ sec1, jwk }, token, label) => {
    let said
    try {
      const { protectedHeader, payload } = await jose.jwtVerify(token, await jose.importJWK(jwk, alg))
      said = ['ok', protectedHeader, payload]
    } catch (error) {
      said = [code_of(error)]
    }
    say('verify-signed', sec1, token, said, [alg], label)
  }
  const of_rfc = (x, y) => ({ sec1: Buffer.concat([Buffer.from([4]), from64(x), from64(y)]), jwk: { kty: 'EC', crv: 'P-256', x, y } })
  await signed(of_rfc('l8tFrhx-34tV3hRICRDY9zCkDlpBhF42UQUfWVAWBFs', '9VE4jf_Ok_o64zbTTlcuNJajHmt6v9TDVrU0CdvGRDA'),
    'eyJ0eXAiOiJkcG9wK2p3dCIsImFsZyI6IkVTMjU2IiwiandrIjp7Imt0eSI6IkVDIiwieCI6Imw4dEZyaHgtMzR0VjNoUklDUkRZOXpDa0RscEJoRjQyVVFVZldWQVdCRnMiLCJ5IjoiOVZFNGpmX09rX282NHpiVFRsY3VOSmFqSG10NnY5VERWclUwQ2R2R1JEQSIsImNydiI6IlAtMjU2In19.eyJqdGkiOiItQndDM0VTYzZhY2MybFRjIiwiaHRtIjoiUE9TVCIsImh0dSI6Imh0dHBzOi8vc2VydmVyLmV4YW1wbGUuY29tL3Rva2VuIiwiaWF0IjoxNTYyMjYyNjE2fQ.2-GxA6T8lP4vfrg8v-FdWP0A0zdrj8igiMLvqRMUvwnQg4PtFLbdLXiOSsX0x7NVY-FNyJK70nfbV37xRZT3Lg',
    'RFC 9449, figure 2')
  await signed(of_rfc('l8tFrhx-34tV3hRICRDY9zCkDlpBhF42UQUfWVAWBFs', '9VE4jf_Ok_o64zbTTlcuNJajHmt6v9TDVrU0CdvGRDA'),
    'eyJ0eXAiOiJkcG9wK2p3dCIsImFsZyI6IkVTMjU2IiwiandrIjp7Imt0eSI6IkVDIiwieCI6Imw4dEZyaHgtMzR0VjNoUklDUkRZOXpDa0RscEJoRjQyVVFVZldWQVdCRnMiLCJ5IjoiOVZFNGpmX09rX282NHpiVFRsY3VOSmFqSG10NnY5VERWclUwQ2R2R1JEQSIsImNydiI6IlAtMjU2In19.eyJqdGkiOiJlMWozVl9iS2ljOC1MQUVCIiwiaHRtIjoiR0VUIiwiaHR1IjoiaHR0cHM6Ly9yZXNvdXJjZS5leGFtcGxlLm9yZy9wcm90ZWN0ZWRyZXNvdXJjZSIsImlhdCI6MTU2MjI2MjYxOCwiYXRoIjoiZlVIeU8ycjJaM0RaNTNFc05yV0JiMHhXWG9hTnk1OUlpS0NBcWtzbVFFbyJ9.2oW9RP35yRqzhrtNP86L-Ey71EOptxRimPPToA1plemAgR6pxHF8y6-yqyVnmcw6Fy1dqd-jfxSYoMxhAJpLjA',
    'RFC 9449, figure 13')

  for (let i = 0; i < 40; i++) {
    const it = pair()
    const proof = { jti: some(12).toString('base64url'), htm: 'POST', htu: 'https://pds.test/oauth/token', iat: NOW / 1000 }
    const h = b64({ typ: 'dpop+jwt', alg, jwk: it.jwk })
    const c = b64(proof)
    const token = it.sign(`${h}.${c}`)
    await signed(it, token, 'good')
    if (i >= 1) continue

    const { r, s } = it.raw(`${h}.${c}`)
    const pair_of = (a, b) => Buffer.concat([bytes_of(a), bytes_of(b)])
    const der = (b) => Buffer.from(new noble.Signature(r, b).toDERRawBytes())
    for (const [label, bytes] of [
      ['the other s', pair_of(r, n - s)], ['in DER', der(s)], ['the other s in DER', der(n - s)], ['r and s swapped', pair_of(s, r)], ['r and s 0', pair_of(0n, 0n)], ['r 0', pair_of(0n, s)], ['s 0', pair_of(r, 0n)],
      ['r the order', pair_of(n, s)], ['s the order', pair_of(r, n)], ['r and s 1', pair_of(1n, 1n)], ['r and s of 255 in each byte', Buffer.alloc(64, 255)], ['r and s 0 in DER', Buffer.from([0x30, 6, 2, 1, 0, 2, 1, 0])],
      ['64 bytes of DER with r and s 1', Buffer.concat([Buffer.from([0x30, 62, 2, 28]), Buffer.alloc(27), Buffer.from([1, 2, 30]), Buffer.alloc(29), Buffer.from([1])])],
      ['a recovery byte in front', Buffer.concat([Buffer.from([27]), pair_of(r, s)])], ['a recovery byte behind', Buffer.concat([pair_of(r, s), Buffer.from([0])])],
      ['63 bytes', pair_of(r, s).subarray(0, 63)], ['32 bytes', pair_of(r, s).subarray(0, 32)], ['no bytes', Buffer.alloc(0)], ['twice', Buffer.concat([pair_of(r, s), pair_of(r, s)])],
      ['an HMAC with the key', createHmac('sha256', it.sec1).update(`${h}.${c}`).digest()],
    ]) await signed(it, `${h}.${c}.${b64(bytes)}`, `signature: ${label}`)
    for (let bit = 0; bit < 512; bit += 13) {
      const flipped = pair_of(r, s)
      flipped[bit >> 3] ^= 1 << (bit & 7)
      await signed(it, `${h}.${c}.${b64(flipped)}`, 'signature with one bit off')
    }
    const last = token.split('.')[2]
    for (const [label, header] of headers('dpop+jwt', alg)) {
      await signed(it, it.sign(`${b64(header)}.${c}`), `${label}, signed`)
      await signed(it, `${b64(header)}.${c}.${last}`, `${label}, with a signature for something else`)
      await signed(it, `${b64(header)}.${c}.`, `${label}, without a signature`)
    }
    for (const typ of ['at+jwt', 'refresh+jwt', 'JWT', 'application/dpop+jwt', '']) await signed(it, it.sign(`${b64({ typ, alg })}.${c}`), `typ ${typ}, signed`)
    for (const [label, body] of claim_texts(proof)) await signed(it, it.sign(`${h}.${b64(body)}`), `${label}, signed`)
    const assertion = { iss: 'https://app.test/client.json', sub: 'https://app.test/client.json', aud: 'https://pds.test', jti: 'a', iat: NOW / 1000 }
    await signed(it, it.sign(`${b64({ alg, kid: 'k' })}.${b64(assertion)}`), "a client's assertion")
    await signed(it, `${h}.${b64({ ...proof, htm: 'GET' })}.${last}`, 'other claims')
    await signed(pair(), token, 'another key')
    const other = pair()
    await signed(other, other.sign(`${h}.${c}`), "signed by another key than the header's")
    for (const [label, whole] of texts(token)) await signed(it, whole, label)
    for (const [name, part, whole] of [['header', h, (it) => `${it}.${c}`], ['claims', c, (it) => `${h}.${it}`]]) {
      for (const [label, spelt] of spellings(part)) await signed(it, it.sign(whole(spelt)), `${name}: ${label}, signed`)
    }
    await signed(it, it.sign(`${h}.${b64({ ...proof, a: 'a'.repeat(LONGEST) })}`), 'a very long token')
    for (let j = 0; j < 200; j++) await signed(it, mangled(token), 'mangled')
    for (let j = 0; j < 150; j++) {
      const [header, body] = mangled(`${h}.${c}`).split('.')
      await signed(it, it.sign(`${header}.${body ?? ''}`), 'mangled, and then signed')
    }
    for (let j = 0; j < 200; j++) {
      const header = below(2) ? { typ: 'dpop+jwt', alg } : any_json(['alg', 'alg', 'typ', 'crit', 'jwk', alg, alg, 'none', 'dpop+jwt'])
      await signed(it, it.sign(`${b64(header)}.${b64(any_json(['jti', 'htm', 'htu', 'nonce', 'ath', 'x']))}`), 'any JSON, signed')
    }
  }
}

// ---- What we signed

const check = async () => {
  let input = ''
  for await (const chunk of process.stdin) input += chunk
  const counts = {}
  for (const line of input.trim().split('\n')) {
    const [kind, key, token, header, claims] = line.split(' ').map((field, i) => (i ? Buffer.from(field, 'hex').toString() : field))
    const [verdict, read, said] = await (kind === 'hs' ? ask_hs(key, token) : ask_service(key, token))
    const right = verdict === 'ok' && JSON.stringify(read) === JSON.stringify(JSON.parse(header)) && JSON.stringify(said) === JSON.stringify(JSON.parse(claims))
    if (!right) {
      console.error(`the reference: ${verdict} for ${line}`)
      process.exit(1)
    }
    counts[kind] = (counts[kind] ?? 0) + 1
  }
  console.log('the reference reads what we signed:', JSON.stringify(counts))
}

if (mode === 'check') {
  await check()
} else {
  console.log('# Made by gen/reference.mjs, whose head says what the fields are')
  await session()
  await service_tokens()
  await expiry()
  await other_types()
  await signed_tokens()
}
