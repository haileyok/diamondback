// Makes vectors with the reference's own code: a built checkout of bluesky-social/atproto, which this only reads.
//
//   node reference.mjs ATPROTO KIND > ../reference-KIND.txt     KIND: signatures, retry, digests, verdicts, points, sec1, shared or scrypt
//   node reference.mjs ATPROTO interop > ../interop.txt               atproto's own fixtures, as lines
//
// Made with 941254a16eff3521541b00235d0fce711bdf7b22 (@noble/curves 1.8.0).
import { createECDH, createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { pathToFileURL } from 'node:url'

const [root, kind] = process.argv.slice(2)
const load = (path) => import(pathToFileURL(`${root}/packages/${path}`))
const crypto = await load('crypto/dist/index.js')
const require = createRequire(`${root}/packages/crypto/dist/index.js`)
const { secp256k1 } = require('@noble/curves/secp256k1')
const { p256 } = require('@noble/curves/p256')

// Bytes that look random and are the same in each run.
let counter = 0
const some = (n) => {
  let out = Buffer.alloc(0)
  while (out.length < n) out = Buffer.concat([out, createHash('sha256').update(`diamondback ${kind} ${counter++}`).digest()])
  return out.subarray(0, n)
}
const hex = (bytes) => (bytes.length ? Buffer.from(bytes).toString('hex') : '-')
const text = (value) => hex(Buffer.from(value, 'utf8'))
const name_of = (label) => label.replaceAll(' ', '_')
const sha256 = (bytes) => createHash('sha256').update(bytes).digest()
const curves = {
  k256: { noble: secp256k1, Keypair: crypto.Secp256k1Keypair, alg: 'ES256K' },
  p256: { noble: p256, Keypair: crypto.P256Keypair, alg: 'ES256' },
}

const kinds = {
  // curve secret message signature public did:key
  async signatures() {
    for (let i = 0; i < 1500; i++) {
      for (const [name, { noble, Keypair }] of Object.entries(curves)) {
        const n = noble.CURVE.n
        const secret = i < 4 ? Buffer.from([1n, 2n, n - 1n, n - 2n][i].toString(16).padStart(64, '0'), 'hex') : some(32)
        const key = await Keypair.import(secret, { exportable: true })
        const message = some(i % 70)
        console.log(name, hex(secret), hex(message), hex(await key.sign(message)), hex(noble.getPublicKey(secret, true)), key.did())
      }
    }
  },

  // curve secret public(compressed) public(65 bytes) x label: the x of the shared point. noble and OpenSSL say the same of each
  async shared() {
    for (const [name, { noble }] of Object.entries(curves)) {
      const { ProjectivePoint: Point, CURVE } = noble
      const { n, p } = CURVE
      const number = (it) => Buffer.from(it.toString(16).padStart(64, '0'), 'hex')
      const secrets = { one: 1n, two: 2n, 'the order less one': n - 1n, 'the order less two': n - 2n, half: n >> 1n, 'half and one': (n >> 1n) + 1n, 'half and two': (n >> 1n) + 2n, 'two to the 255': 1n << 255n, 'less than half by a digit': (n >> 1n) - 8n }
      for (const it of [3, 7, 8, 9, 15, 16, 17, 127, 128, 136]) secrets[`small, ${it}`] = BigInt(it)
      // The digits are taken from the number with 8 in each place added
      for (const it of ['8', '7', '9', 'f', '1', '0f', 'f0', '80', '08']) secrets[`only ${it}`] = BigInt(`0x0${it.repeat(63 / it.length)}`)
      for (const bits of [248, 192, 128, 64]) secrets[`${256 - bits} zero bits in front`] = BigInt(`0x${hex(some(bits / 8))}`)
      for (const bits of [8, 64, 128, 192]) secrets[`${bits} zero bits behind`] = (BigInt(`0x${hex(some(24))}`) << BigInt(bits)) % n || 1n
      for (let i = 0; i < 6; i++) secrets[`some ${i}`] = BigInt(`0x${hex(some(32))}`) % n
      const own = BigInt(`0x${hex(some(32))}`) % n
      const xs = []
      for (const start of [1n, 1n << 32n, 1n << 200n, p - 3n]) {
        // The next x from here on that has a point
        for (let x = start, found = 0; found < 2; x += start === p - 3n ? -1n : 1n) {
          try {
            xs.push([`x near ${start.toString(16)}`, Point.fromHex(Buffer.concat([Buffer.from([2 + found]), number(x)]))])
            found++
          } catch {}
        }
      }
      const shares = [
        ['the base point', () => Point.BASE], ['its opposite', () => Point.BASE.negate()], ['twice the base point', () => Point.BASE.double()], ['eight times', () => Point.BASE.multiply(8n)],
        ["the key's own", (secret) => Point.BASE.multiply(secret)], ["the key's own, opposite", (secret) => Point.BASE.multiply(secret).negate()], ['another', () => Point.BASE.multiply(own)], ["another's opposite", () => Point.BASE.multiply(own).negate()],
        ...xs.map(([label, point]) => [label, () => point]),
      ]
      const openssl = createECDH(name === 'k256' ? 'secp256k1' : 'prime256v1')
      for (const [what, secret] of Object.entries(secrets)) {
        for (const [whose, point_of] of shares) {
          const point = point_of(secret)
          const x = noble.getSharedSecret(number(secret), point.toRawBytes(true), true).slice(1)
          openssl.setPrivateKey(number(secret))
          if (openssl.computeSecret(point.toRawBytes(false)).compare(x) !== 0) throw new Error(`noble and OpenSSL differ: ${what}, ${whose}`)
          console.log(name, hex(number(secret)), hex(point.toRawBytes(true)), hex(point.toRawBytes(false)), hex(x), name_of(`${what}, ${whose}`))
        }
      }
    }
  },

  // curve did:key message signature strict malleable label
  async verdicts() {
    for (const [name, { noble, Keypair, alg }] of Object.entries(curves)) {
      const n = noble.CURVE.n
      const bytes32 = (x) => Buffer.from(x.toString(16).padStart(64, '0'), 'hex')
      const compact = (r, s) => Buffer.concat([bytes32(r), bytes32(s)])
      const integer = (x) => {
        let digits = x.toString(16)
        if (digits.length % 2) digits = '0' + digits
        const bytes = Buffer.from(digits, 'hex')
        return bytes[0] & 0x80 ? Buffer.concat([Buffer.from([0]), bytes]) : bytes
      }
      const short = (tag, body) => Buffer.concat([Buffer.from([tag, body.length]), body])
      const der = (r, s) => short(0x30, Buffer.concat([short(2, r), short(2, s)]))
      const line = async (did, message, sig, label) => {
        const ask = async (options) => {
          try {
            return await crypto.verifySignature(did, message, sig, options)
          } catch {
            return false
          }
        }
        const strict = await ask({})
        const malleable = await ask({ allowMalleableSig: true })
        console.log(name, did, hex(message), hex(sig), Number(strict), Number(malleable), name_of(label))
      }
      for (let i = 0; i < 40; i++) {
        const key = await Keypair.import(some(32), { exportable: true })
        const did = key.did()
        const message = some(20)
        const { r, s } = noble.Signature.fromCompact(await key.sign(message))
        const high = n - s
        const [ri, si, hi] = [integer(r), integer(s), integer(high)]
        await line(did, message, compact(r, s), 'low s')
        await line(did, message, compact(r, high), 'high s')
        await line(did, message, der(ri, si), 'der low s')
        await line(did, message, der(ri, hi), 'der high s')
        await line(did, some(20), compact(r, s), 'another message')
        await line(did, message, compact(s, r), 'swapped')
        const flipped = compact(r, s)
        flipped[i % 64] ^= 1 << i % 8
        await line(did, message, flipped, 'one bit off')
        if (i >= 8) continue
        const top = (1n << 256n) - 1n
        for (const [label, a, b] of [
          ['r 0', 0n, s], ['s 0', r, 0n], ['r n', n, s], ['s n', r, n], ['r + n', r + n <= top ? r + n : top, s],
          ['both 0', 0n, 0n], ['r all ones', top, s], ['s all ones', r, top], ['r 1 s 1', 1n, 1n],
          ['r n-1', n - 1n, s], ['s n-1', r, n - 1n],
        ]) {
          await line(did, message, compact(a, b), label)
          await line(did, message, der(integer(a), integer(b)), 'der ' + label)
        }
        const good = der(ri, si)
        const cut = (at, count, ...more) => Buffer.concat([good.subarray(0, at), Buffer.from(more), good.subarray(at + count)])
        await line(did, message, Buffer.alloc(0), 'empty')
        await line(did, message, compact(r, s).subarray(0, 63), '63 bytes')
        await line(did, message, Buffer.concat([compact(r, s), Buffer.from([0])]), '65 bytes')
        await line(did, message, Buffer.concat([good, Buffer.from([0])]), 'der trailing byte')
        await line(did, message, good.subarray(0, -1), 'der cut short')
        await line(did, message, short(0x30, Buffer.concat([short(2, ri), short(2, si), Buffer.from([5, 0])])), 'der trailing field')
        await line(did, message, cut(0, 1, 0x31), 'der wrong tag')
        await line(did, message, cut(2, 1, 3), 'der wrong integer tag')
        await line(did, message, cut(1, 1, 0x81, good[1]), 'der needless long length')
        await line(did, message, cut(1, 1, 0x80), 'der indefinite length')
        await line(did, message, der(Buffer.concat([Buffer.from([0]), ri]), si), 'der needless zero')
        await line(did, message, der(ri, Buffer.concat([Buffer.from([0, 0]), si])), 'der two needless zeros')
        await line(did, message, der(Buffer.alloc(0), si), 'der empty r')
        await line(did, message, der(Buffer.from([0]), si), 'der r is one zero')
        await line(did, message, der(bytes32((1n << 255n) | r), si), 'der negative r')
        await line(did, message, der(Buffer.concat([Buffer.from([1]), ri]), si), 'der r of 33 bytes or more')
        const long = Buffer.concat([Buffer.from([1]), some(150)])
        const body = Buffer.concat([Buffer.from([2, 0x81, long.length]), long, short(2, si)])
        await line(did, message, Buffer.concat([Buffer.from([0x30, 0x81, body.length]), body]), 'der long r')
        await line(did, message, Buffer.concat([Buffer.from([0x30, 0x82, 0, body.length]), body]), 'der zero in long length')
        await line(did, message, Buffer.concat([Buffer.from([0x30, 0x84, 0x80, 0, 0, 0]), body]), 'der length of 2 ^ 31')
        await line(did, message, Buffer.concat([Buffer.from([0x30, 0x85, 1, 0, 0, 0, 0]), body]), 'der length of 5 bytes')
      }

      // r and s side by side that verify, and whose 64 bytes are also DER, or nearly. The key is worked out from them.
      const both = async (label, front, fix = (bytes) => bytes) => {
        for (let made = 0; made < 4; ) {
          const sig = fix(Buffer.concat([Buffer.from(front), some(64 - front.length)]))
          const message = some(20)
          let did
          try {
            const point = noble.Signature.fromCompact(sig).addRecoveryBit(0).recoverPublicKey(sha256(message))
            did = crypto.formatDidKey(alg, point.toRawBytes(true))
          } catch {
            continue // Half of all numbers are no point's x.
          }
          await line(did, message, sig, label)
          made++
        }
      }
      const at = (place, ...bytes) => (sig) => (sig.set(bytes, place), sig)
      const twenty_nines = (sig) => at(33, 2, 29, 1)(at(32, 5)(sig))
      await both('compact that is DER with numbers in range', [0x30, 62, 2, 29, 1], twenty_nines)
      await both('compact that is DER with an empty r', [0x30, 62, 2, 0, 2, 58, 1])
      await both('compact that is DER with a large r', [0x30, 62, 2, 40, 1], at(44, 2, 18, 1))
      await both('compact that is DER but for a needless zero', [0x30, 62, 2, 29, 0, 1], twenty_nines)
      await both('compact that is DER but for its length', [0x30, 61, 2, 29, 1], twenty_nines)

      // An s that would be right if it were taken modulo the order.
      for (let s = 1n, made = 0; made < 8; s++) {
        const message = some(20)
        let did
        try {
          const point = noble.Signature.fromCompact(compact(1n + (BigInt('0x' + some(32).toString('hex')) % (n - 1n)), s)).addRecoveryBit(0)
          did = crypto.formatDidKey(alg, point.recoverPublicKey(sha256(message)).toRawBytes(true))
          await line(did, message, compact(point.r, s), 'small s')
          await line(did, message, compact(point.r, s + n), 'small s + n')
        } catch {
          continue // No point has this x.
        }
        made++
      }

      // The point's x is from the order up, so r is x less the order. That never happens by chance. The key is worked out again.
      for (let r = 1n, made = 0; made < 12; r++) {
        const message = some(20)
        const s = 1n + (BigInt('0x' + some(32).toString('hex')) % (n / 2n))
        let did
        try {
          const signature = noble.Signature.fromCompact(compact(r, s)).addRecoveryBit(2 + (made % 2))
          did = crypto.formatDidKey(alg, signature.recoverPublicKey(sha256(message)).toRawBytes(true))
        } catch {
          continue // No point has this x.
        }
        await line(did, message, compact(r, s), 'x above the order')
        await line(did, message, compact(r + 1n, s), 'x above the order, but not that of r')
        await line(did, message, compact(r + n, s), 'x above the order, and r is x')
        made++
      }
    }
  },

  // The same for P-256 where the first nonce is refused, as it isn't below the order. That happens once in 2^32 times, and was
  // looked for with the key of RFC 6979's A.2.5.
  async retry() {
    const secret = Buffer.from('c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721', 'hex')
    const message = Buffer.from('0000000032f077a2', 'hex')
    const key = await crypto.P256Keypair.import(secret)
    console.log('p256', hex(secret), hex(message), hex(await key.sign(message)), hex(p256.getPublicKey(secret, true)), key.did())
  },

  // sign curve secret digest signature | check curve compressed digest signature strict malleable label
  //
  // These need a digest of their own choice, so they ask the library itself, with the options that the reference's packages give it.
  async digests() {
    for (const [name, { noble }] of Object.entries(curves)) {
      const n = noble.CURVE.n
      const G = noble.ProjectivePoint.BASE
      const number = () => (BigInt('0x' + some(32).toString('hex')) % (n - 1n)) + 1n
      const bytes32 = (x) => Buffer.from(x.toString(16).padStart(64, '0'), 'hex')
      const mod = (x) => ((x % n) + n) % n
      const inverse = (x) => {
        let [a, b, u, v] = [mod(x), n, 1n, 0n]
        while (a > 1n) [a, b, u, v] = [b % a, a, v - (b / a) * u, u]
        return mod(u)
      }
      const top = (1n << 256n) - 1n
      const digests = [0n, 1n, n / 2n, n - 1n, n, n + 1n, top - 1n, top]
      for (const secret of [1n, 2n, n / 2n, n / 2n + 1n, n - 2n, n - 1n, number(), number()]) {
        for (const digest of [...digests, n + (number() % (top - n)), number()]) {
          const signature = noble.sign(bytes32(digest), bytes32(secret), { lowS: true }).toCompactRawBytes()
          console.log('sign', name, hex(bytes32(secret)), hex(bytes32(digest)), hex(signature))
        }
      }
      const line = (Q, digest, r, s, label) => {
        const signature = Buffer.concat([bytes32(r), bytes32(s)])
        const key = Q.toRawBytes(true)
        const ask = (options) => Number(noble.verify(signature, bytes32(digest), key, options))
        const verdicts = [ask({ format: 'compact', lowS: true }), ask({ lowS: false })]
        console.log('check', name, hex(key), hex(bytes32(digest)), hex(signature), ...verdicts, name_of(label))
      }
      for (let i = 0; i < 12; i++) {
        // The key for which (r, s) signs the digest, if R is k G.
        const k = number()
        const r = mod(G.multiply(k).toAffine().x)
        const digest = [number(), ...digests][i % 9]
        for (const [s, label] of [[n / 2n, 's half the order'], [n / 2n + 1n, 's just over half'], [1n, 's 1'], [n - 1n, 's n-1']]) {
          line(G.multiply(mod((s * k - digest) * inverse(r))), digest, r, s, label)
        }
        // Here z G + r Q is infinity, whatever s is, or both halves of it are the same point.
        const [d, any, s] = [number(), number(), 1n + (number() % (n / 2n))]
        line(G.multiply(d), mod(-any * d), any, s, 'sum at infinity')
        line(G.multiply(d), mod(any * d), any, s, 'halves the same, r another')
        const R = mod(any * d)
        const doubled = mod(G.multiply(mod(2n * R * inverse(s))).toAffine().x)
        if (doubled !== any) line(G.multiply(d), R, doubled, s, 'x of a doubling, for another r')
        const twice = number()
        const right = mod(G.multiply(twice).toAffine().x)
        // u1 = u2 d = twice / 2, so that the sum is a doubling and the signature is right.
        const w = 1n + (number() % (n / 2n))
        const key = mod(twice * inverse(2n) * w * inverse(right))
        line(G.multiply(key), mod(right * key), right, w, 'a doubling')
      }
    }
  },

  // curve compressed verdict        x = 0 isn't here: tools/crypto/tests/curve.rs has it
  async points() {
    for (const [name, { noble }] of Object.entries(curves)) {
      const say = (first, x) => {
        const bytes = Buffer.concat([Buffer.from([first]), x])
        let ok = true
        try {
          noble.ProjectivePoint.fromHex(bytes).assertValidity()
        } catch {
          ok = false
        }
        console.log(name, hex(bytes), Number(ok))
      }
      const number = (x) => Buffer.from(x.toString(16).padStart(64, '0'), 'hex')
      for (let i = 0; i < 500; i++) say(2 + (i % 2), some(32))
      for (let i = 1n; i <= 100n; i++) for (const x of [i, noble.CURVE.p - i, noble.CURVE.n + i - 50n]) say(2 + Number(i % 2n), number(x))
    }
  },

  // curve bytes did:key label       or - if the reference refuses the bytes. As @atproto/identity reads the keys of older DID documents,
  // whose type is Ecdsa...VerificationKey2019: formatDidKey of what the multibase holds.
  async sec1() {
    const { getDidKeyFromMultibase } = await load('identity/dist/did/atproto-data.js')
    const base58 = createRequire(`${root}/packages/crypto/dist/index.js`)('uint8arrays')
    // Points whose y is so small that y + p still has 256 bits.
    const small = {
      k256: [0x1fe1e5ef3fceb5c135ab7741333ce5a6e80d68167653f6b2b24bcbcfaaaff507n, 1n],
      p256: [0xd7325d7646cd60d80a92738ceb345f844cffaf35841022cab176f692de8de1d7n, 5n],
    }
    for (const [name, { noble }] of Object.entries(curves)) {
      const p = noble.CURVE.p
      const type = name === 'k256' ? 'EcdsaSecp256k1VerificationKey2019' : 'EcdsaSecp256r1VerificationKey2019'
      const bytes32 = (x) => Buffer.from(x.toString(16).padStart(64, '0'), 'hex')
      const line = (bytes, label) => {
        let key
        try {
          key = getDidKeyFromMultibase({ type, publicKeyMultibase: 'z' + base58.toString(bytes, 'base58btc') })
        } catch {
          key = '-'
        }
        console.log(name, hex(bytes), key, name_of(label))
      }
      const long = (x, y, first = 4) => Buffer.concat([Buffer.from([first]), bytes32(x), bytes32(y)])
      for (let i = 0; i < 100; i++) {
        const key = noble.getPublicKey(some(32), false)
        const { x, y } = noble.ProjectivePoint.fromHex(key).toAffine()
        line(noble.ProjectivePoint.fromHex(key).toRawBytes(true), 'compressed')
        line(Buffer.from(key), 'uncompressed')
        if (i >= 10) continue
        line(long(x, p - y), 'uncompressed, opposite y')
        line(long(x, y ^ 1n), 'y off by one')
        line(long(y, x), 'x and y exchanged')
        for (const first of [0, 2, 3, 5, 6, 7, 0x40]) line(long(x, y, first), `65 bytes that begin with ${first}`)
        line(Buffer.concat([Buffer.from([4]), bytes32(x)]), '33 bytes that begin with 4')
        line(Buffer.from(key).subarray(1), 'only x and y')
        line(Buffer.from(key).subarray(0, 64), '64 bytes')
        line(Buffer.concat([Buffer.from(key), Buffer.from([0])]), '66 bytes')
        line(Buffer.from(key).subarray(1, 33), 'only x')
      }
      const [x, y] = small[name]
      line(long(x, y), 'small y')
      line(long(x, y + p), 'small y + p')
      line(long(x, p - y), 'p - small y')
      for (let small_x = 1n, made = 0; made < 4; small_x++) {
        try {
          const point = noble.ProjectivePoint.fromHex(Buffer.concat([Buffer.from([2]), bytes32(small_x)])).toAffine()
          line(long(small_x, point.y), 'small x')
          line(long(small_x + p, point.y), 'small x + p')
          made++
        } catch {}
      }
      line(long(0n, 0n), 'both 0')
      line(long(p, p), 'both p')
      line(Buffer.from([0]), 'infinity')
      line(Buffer.alloc(0), 'nothing')
      line(Buffer.alloc(33), '33 zeros')
      line(Buffer.alloc(65, 255), '65 of 255')
    }
  },

  // did-key curve secret did:key | signature did:key message signature verdict
  async interop() {
    const read = (name) => JSON.parse(readFileSync(`${root}/interop-test-files/crypto/${name}.json`))
    const base58 = createRequire(`${root}/packages/crypto/dist/index.js`)('uint8arrays')
    for (const [name, suite] of [['k256', 'K256'], ['p256', 'P256']]) {
      for (const { privateKeyBytesHex, privateKeyBytesBase58, publicDidKey } of read(`w3c_didkey_${suite}`)) {
        console.log('did-key', name, privateKeyBytesHex ?? hex(base58.fromString(privateKeyBytesBase58, 'base58btc')), publicDidKey)
      }
    }
    for (const { messageBase64, publicKeyDid, signatureBase64, validSignature } of read('signature-fixtures')) {
      const bytes = (value) => hex(Buffer.from(value, 'base64'))
      console.log('signature', publicKeyDid, bytes(messageBase64), bytes(signatureBase64), Number(validSignature))
    }
  },

  // hash password salt stored | app did password stored | verify password stored verdict
  async scrypt() {
    const { hashWithSalt, hashAppPassword, verify } = await load('pds/dist/account-manager/helpers/scrypt.js')
    const passwords = ['', 'hunter2', 'correct horse battery staple', 'pässwörd', '🦋🦋', 'a'.repeat(256), 'x'.repeat(63),
      'x'.repeat(64), 'x'.repeat(65), 'nul\0inside', '\ufffd']
    for (const password of passwords) {
      const salt = some(16).toString('hex')
      const stored = await hashWithSalt(password, salt)
      console.log('hash', text(password), salt, stored)
      for (const [tried, against] of [
        [password, stored], [password + 'x', stored], [password, stored.toUpperCase()], [password, stored + ':more'],
        [password, stored.slice(0, -2)], [password, stored.slice(0, -1)], [password, salt], [password, salt + ':'],
        [password, stored + '00'],
      ]) {
        console.log('verify', text(tried), text(against), Number(await verify(tried, against)))
      }
    }
    // Salts that no server would write
    for (const salt of ['', 'zz', 'ABCDEF', 'ü', some(40).toString('hex')]) {
      const stored = await hashWithSalt('hunter2', salt)
      console.log('verify', text('hunter2'), text(stored), Number(await verify('hunter2', stored)))
    }
    for (const did of ['did:plc:ewvi7nxzyoun6zhxrhs64oiz', 'did:web:example.com']) {
      const password = 'abcd-efgh-ijkl-mnop'
      console.log('app', text(did), text(password), await hashAppPassword(did, password))
    }
  },
}
console.log(`# Made by gen/reference.mjs ${kind}`)
await kinds[kind]()
