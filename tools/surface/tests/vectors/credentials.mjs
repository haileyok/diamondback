// What the reference's AuthVerifier says to each kind of credentials, for each kind of method. Writes credentials.json.
//
//   node credentials.mjs REFERENCE > credentials.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a. The tokens don't depend on the time: they were made in 1970
// and end then or in 2100.
import { createHash, createHmac } from 'node:crypto'
import { ServerResponse } from 'node:http'
import { createRequire } from 'node:module'
import { join } from 'node:path'

const pds = join(process.argv[2], 'packages/pds')
const require = createRequire(join(pds, 'package.json'))
const { AuthVerifier, createSecretKeyObject } = await import(join(pds, 'dist/auth-verifier.js'))
const { AuthScope, ACCESS_FULL } = await import(join(pds, 'dist/auth-scope.js'))
const { IdResolver } = await import(require.resolve('@atproto/identity'))
const { Secp256k1Keypair, P256Keypair } = await import(require.resolve('@atproto/crypto'))
const { XRPCError } = await import(require.resolve('@atproto/xrpc-server'))

// As in world.rs
const SECRET = 'a secret of the tests'
const US = 'did:web:pds.test'
const NEVER = 4102444800

const key = async (kind, name) => kind.import(createHash('sha256').update(name).digest())
const alice = await key(Secp256k1Keypair, 'alice')
const bob = await key(P256Keypair, 'bob')
const other = await key(Secp256k1Keypair, 'other')

// ---- Who there is

const did = (name) => `did:plc:${name.padEnd(24, 'a')}`
const accounts = { [did('active')]: 'active', [did('takendown')]: 'takendown', [did('deactivated')]: 'deactivated' }
const multikey = (pair) => pair.did().slice('did:key:'.length)
const document = (id, methods) => [200, {
  '@context': ['https://www.w3.org/ns/did/v1'],
  id,
  alsoKnownAs: ['at://someone.example.zz'],
  verificationMethod: methods.map(([name, type, publicKeyMultibase]) => ({ id: `${id}#${name}`, type, controller: id, publicKeyMultibase })),
  service: [],
}]
const documents = {
  [did('alice')]: document(did('alice'), [['atproto', 'Multikey', multikey(alice)], ['atproto_label', 'Multikey', multikey(bob)]]),
  [did('bob')]: document(did('bob'), [['atproto', 'Multikey', multikey(bob)]]),
  [did('keyless')]: document(did('keyless'), [['atproto_label', 'Multikey', multikey(alice)]]),
  [did('badkey')]: document(did('badkey'), [['atproto', 'Multikey', 'zzzzzz']]),
  [did('strangekey')]: document(did('strangekey'), [['atproto', 'Ed25519VerificationKey2020', multikey(alice)]]),
  [did('another')]: document(did('alice'), [['atproto', 'Multikey', multikey(alice)]]),
  [did('gone')]: [410, { message: 'DID not available' }],
  [did('broken')]: [500, { message: 'no' }],
  'did:web:alice.example.zz': document('did:web:alice.example.zz', [['atproto', 'Multikey', multikey(alice)]]),
  'did:web:empty.example.zz': [500, {}],
}
const pages = Object.fromEntries(Object.entries(documents).map(([id, answer]) => [
  id.startsWith('did:plc:') ? `https://plc.test/${encodeURIComponent(id)}` : `https://${id.slice(8)}/.well-known/did.json`,
  answer,
]))
const fetch = async (url) => {
  const [status, body] = pages[String(url)] ?? (String(url).startsWith('https://plc.test/') ? [404, {}] : [])
  if (!status) throw new TypeError('fetch failed')
  return new Response(JSON.stringify(body), { status })
}

// ---- The methods

const accountManager = {
  getAccount: async (id) => accounts[id] ? { did: id, takedownRef: accounts[id] === 'takendown' ? 'x' : null, deactivatedAt: accounts[id] === 'deactivated' ? 'x' : null } : null,
}
const verifier = new AuthVerifier(accountManager, new IdResolver({ plcUrl: 'https://plc.test', fetch }), {}, {
  publicUrl: 'https://pds.test',
  jwtKey: createSecretKeyObject(SECRET),
  adminPass: 'admin-pass',
  dids: { pds: US, modService: did('alice') },
})
const authorize = () => {}
const METHODS = {
  'com.atproto.server.getSession': verifier.authorization({ additional: [AuthScope.SignupQueued], authorize }),
  'com.atproto.repo.createRecord': verifier.authorization({ authorize }),
  'com.atproto.server.refreshSession': verifier.refresh(),
  'com.atproto.server.deleteSession': verifier.refresh({ allowExpired: true }),
  'com.atproto.sync.getLatestCommit': verifier.authorizationOrAdminTokenOptional({ authorize }),
  'com.atproto.sync.listBlobs': verifier.authorizationOrAdminTokenOptional({ additional: [AuthScope.Takendown], authorize }),
  'com.atproto.repo.uploadBlob': verifier.authorizationOrUserServiceAuth({ checkTakedown: true, authorize }),
  'com.atproto.server.createAccount': verifier.userServiceAuthOptional,
  'com.atproto.server.createInviteCode': verifier.adminToken,
  'com.atproto.server.activateAccount': verifier.authorization({ scopes: ACCESS_FULL, authorize }),
  'com.atproto.server.deactivateAccount': verifier.authorization({ additional: [AuthScope.Takendown], scopes: ACCESS_FULL, authorize }),
  'com.atproto.server.requestAccountDelete': verifier.authorization({ checkTakedown: true, scopes: ACCESS_FULL, authorize }),
  'com.atproto.admin.getSubjectStatus': verifier.moderatorOrEntrywayService,
}

// ---- The credentials

const part = (value) => Buffer.from(typeof value === 'string' ? value : JSON.stringify(value)).toString('base64url')
const session = (header, claims, secret = SECRET) => {
  const signed = `${part({ typ: 'at+jwt', alg: 'HS256', ...header })}.${part({ scope: 'com.atproto.access', aud: US, sub: did('active'), iat: 1, exp: NEVER, ...claims })}`
  return `${signed}.${createHmac('sha256', secret).update(signed).digest('base64url')}`
}
const refresh = (header, claims, secret) => session({ typ: 'refresh+jwt', ...header }, { scope: 'com.atproto.refresh', jti: 'an ID', ...claims }, secret)
const service = async (lxm, claims, header, pair = alice, change = (signature) => signature) => {
  const signed = `${part({ typ: 'JWT', alg: pair.jwtAlg, ...header })}.${part({ iat: 1, iss: did('alice'), aud: US, exp: NEVER, lxm, jti: 'x', ...claims })}`
  return `${signed}.${Buffer.from(change(await pair.sign(Buffer.from(signed)))).toString('base64url')}`
}
const ORDER = 0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141n
const highS = (signature) => {
  const s = ORDER - BigInt(`0x${Buffer.from(signature.slice(32)).toString('hex')}`)
  return Buffer.concat([signature.slice(0, 32), Buffer.from(s.toString(16).padStart(64, '0'), 'hex')])
}
const basic = (text) => `Basic ${Buffer.from(text).toString('base64')}`

// A header's value has no space at its ends once it was on the wire.
const headers = {
  'no header': null,
  'an empty header': '',
  'admin': basic('admin:admin-pass'),
  'admin, lower case scheme': basic('admin:admin-pass').replace('Basic', 'basic'),
  'admin, wrong password': basic('admin:admin-pas'),
  'admin, longer password': basic('admin:admin-pass:'),
  'admin, no password': basic('admin:'),
  'admin, no colon': basic('admin'),
  'admin, another name': basic('Admin:admin-pass'),
  'admin, no name': basic(':admin-pass'),
  'basic, not base64': 'Basic %%%',
  'basic, alone': 'Basic',
  'bearer, alone': 'Bearer',
  'bearer, two spaces': `Bearer  ${session()}`,
  'bearer, three parts': 'Bearer a b',
  'bearer, garbage': 'Bearer garbage',
  'bearer, garbage with dots': 'Bearer a.b.c',
  'unknown scheme': 'Token abc',
  'space credential': 'Atproto-Space-Credential abc',
  'access': session(),
  'access, lower case scheme': `bearer ${session()}`,
  'access, upper case scheme': `BEARER ${session()}`,
  'access, app password': session({}, { scope: 'com.atproto.appPass' }),
  'access, privileged app password': session({}, { scope: 'com.atproto.appPassPrivileged' }),
  'access, taken down scope': session({}, { scope: 'com.atproto.takendown' }),
  'access, signup queued': session({}, { scope: 'com.atproto.signupQueued' }),
  'access, unknown scope': session({}, { scope: 'com.atproto.nope' }),
  'access, scope of a refresh token': session({}, { scope: 'com.atproto.refresh' }),
  'access, no scope': session({}, { scope: undefined }),
  'access, scope is a list': session({}, { scope: ['com.atproto.access'] }),
  'access, expired': session({}, { exp: 2 }),
  'access, expired and unknown scope': session({}, { exp: 2, scope: 'x' }),
  'access, another secret': session({}, {}, 'another'),
  'access, another secret and expired': session({}, { exp: 2 }, 'another'),
  'access, for another server': session({}, { aud: 'did:web:other.test' }),
  'access, for another server and expired': session({}, { aud: 'did:web:other.test', exp: 2 }),
  'access, no audience': session({}, { aud: undefined }),
  'access, for us among others': session({}, { aud: ['did:web:other.test', US] }),
  'access, for others': session({}, { aud: ['did:web:other.test'] }),
  'access, unknown account': session({}, { sub: did('unknown') }),
  'access, taken down account': session({}, { sub: did('takendown') }),
  'access, deactivated account': session({}, { sub: did('deactivated') }),
  'access, subject is no DID': session({}, { sub: 'alice.pds.test' }),
  'access, no subject': session({}, { sub: undefined }),
  'access, made in the future': session({}, { iat: NEVER - 1 }),
  'access, made at a text': session({}, { iat: 'now' }),
  'access, made at null': session({}, { iat: null }),
  'access, not yet': session({}, { nbf: NEVER - 1 }),
  'access, already': session({}, { nbf: 1 }),
  'access, from a text on': session({}, { nbf: '1' }),
  'access, ends at a text': session({}, { exp: String(NEVER) }),
  'access, ends at null': session({}, { exp: null }),
  'access, ends at a fraction': session({}, { exp: NEVER + 0.5 }),
  'access, with a key': session({}, { cnf: { jkt: 'x' } }),
  'access, with a method': session({}, { lxm: 'com.atproto.server.getSession' }),
  'access, with a method that is null': session({}, { lxm: null }),
  'access, ID is a number': session({}, { jti: 5 }),
  'access, no type': session({ typ: undefined }),
  'access, type JWT': session({ typ: 'JWT' }),
  'access, type in capitals': session({ typ: 'AT+JWT' }),
  'access, long type': session({ typ: 'application/at+jwt' }),
  'access, says none': session({ alg: 'none' }),
  'access, says HS512': session({ alg: 'HS512' }),
  'access, no algorithm': session({ alg: undefined }),
  'access, without its signature': session().replace(/[^.]*$/, ''),
  'access, four parts': `${session()}.a`,
  'access, two parts': session().replace(/\.[^.]*$/, ''),
  'access, claims are a list': (() => {
    const signed = `${part({ typ: 'at+jwt', alg: 'HS256' })}.${part([])}`
    return `${signed}.${createHmac('sha256', SECRET).update(signed).digest('base64url')}`
  })(),
  'refresh': refresh(),
  'refresh, expired': refresh({}, { exp: 2 }),
  'refresh, expired and for another server': refresh({}, { exp: 2, aud: 'did:web:other.test' }),
  'refresh, no ID': refresh({}, { jti: undefined }),
  'refresh, empty ID': refresh({}, { jti: '' }),
  'refresh, scope of an access token': refresh({}, { scope: 'com.atproto.access' }),
  'refresh, another secret': refresh({}, {}, 'another'),
  'refresh, type of an access token': refresh({ typ: 'at+jwt' }),
  'refresh, not yet': refresh({}, { nbf: NEVER - 1 }),
  'refresh, unknown account': refresh({}, { sub: did('unknown') }),
}
const SERVICE = {
  upload: 'com.atproto.repo.uploadBlob',
  signup: 'com.atproto.server.createAccount',
  moderation: 'com.atproto.admin.getSubjectStatus',
}
for (const [name, lxm] of Object.entries(SERVICE)) {
  const cases = {
    '': [],
    'P-256': [{ iss: did('bob') }, {}, bob],
    'of a labeler': [{ iss: `${did('alice')}#atproto_labeler` }, {}, bob],
    "of a labeler with the account's key": [{ iss: `${did('alice')}#atproto_labeler` }],
    'of another service': [{ iss: `${did('alice')}#atproto_pds` }],
    'of a service without a name': [{ iss: `${did('alice')}#` }],
    'of a service with two': [{ iss: `${did('alice')}#a#b` }],
    'did:web': [{ iss: 'did:web:alice.example.zz' }],
    'did:web without a document': [{ iss: 'did:web:empty.example.zz' }],
    'did:web with a path': [{ iss: 'did:web:alice.example.zz:a' }],
    'another method': [{ iss: 'did:key:zQ3sh' }],
    'issuer is a handle': [{ iss: 'alice.example.zz' }],
    'issuer is empty': [{ iss: '' }],
    'no issuer': [{ iss: undefined }],
    'unknown issuer': [{ iss: did('unknown') }],
    'issuer whose DID ended': [{ iss: did('gone') }],
    'issuer whose document fails': [{ iss: did('broken') }],
    "issuer with another's document": [{ iss: did('another') }],
    'issuer without a key': [{ iss: did('keyless') }],
    'issuer with a bad key': [{ iss: did('badkey') }],
    'issuer with a strange key': [{ iss: did('strangekey') }],
    'for another server': [{ aud: 'did:web:other.test' }],
    'for our service': [{ aud: `${US}#atproto_pds` }],
    'for another server and another key': [{ aud: 'did:web:other.test' }, {}, other],
    'for another server and expired': [{ aud: 'did:web:other.test', exp: 2 }],
    'for another server and method': [{ aud: 'did:web:other.test', lxm: 'a.b.c' }],
    'for another server and unknown issuer': [{ aud: 'did:web:other.test', iss: did('unknown') }],
    'no audience': [{ aud: undefined }],
    'expired': [{ exp: 2 }],
    'expired and another method': [{ exp: 2, lxm: 'a.b.c' }],
    'ends at a fraction': [{ exp: NEVER + 0.5 }],
    'ends far away': [{ exp: 1e300 }],
    'ends before 1970': [{ exp: -5 }],
    'ends at a text': [{ exp: String(NEVER) }],
    'no end': [{ exp: undefined }],
    'for another method': [{ lxm: 'a.b.c' }],
    'method is empty': [{ lxm: '' }],
    'method is null': [{ lxm: null }],
    'method is a number': [{ lxm: 5 }],
    'no method': [{ lxm: undefined }],
    'another method and no issuer': [{ lxm: 'a.b.c', iss: 'x' }],
    'nonce is a number': [{ nonce: 5 }],
    'nonce is zero': [{ nonce: 0 }],
    'another key': [{}, {}, other],
    'type of an access token': [{}, { typ: 'at+jwt' }],
    'type of an access token and expired': [{ exp: 2 }, { typ: 'at+jwt' }],
    'type of a proof': [{}, { typ: 'dpop+jwt' }],
    'no type': [{}, { typ: undefined }],
    'says ES256': [{}, { alg: 'ES256' }],
    'says none': [{}, { alg: 'none' }],
    'no algorithm': [{}, { alg: undefined }],
    'high S': [{}, {}, alice, highS],
    'short signature': [{}, {}, alice, (it) => it.slice(0, 40)],
    'no signature': [{}, {}, alice, () => []],
  }
  for (const [what, args] of Object.entries(cases)) headers[what ? `${name}, ${what}` : name] = await service(lxm, ...args)
  headers[`${name}, two parts`] = (await service(lxm)).replace(/\.[^.]*$/, '')
  headers[`${name}, four parts`] = `${await service(lxm)}.a`
}

// ---- What it says

const causes = {}

const ask = async (method, header, open) => {
  const req = { method: 'GET', url: `/xrpc/${method}`, originalUrl: `/xrpc/${method}`, headers: header === null ? {} : { authorization: header } }
  const res = new ServerResponse(req)
  try {
    const { credentials } = await METHODS[method]({ req, res, params: {} })
    return credentials ? `${credentials.type} ${credentials.did ?? ''} ${credentials.scope ?? ''}`.trim() : 'nobody'
  } catch (err) {
    const { statusCode, payload } = XRPCError.fromError(err)
    // Whoever runs this should see why, in case it is this script's fault.
    if (statusCode === 500) causes[String(err)] = (causes[String(err)] ?? 0) + 1
    return `${statusCode} ${payload.error} ${payload.message}`
  } finally {
    if (res.getHeader('cache-control') !== 'private') open.push(method.split('.').pop())
  }
}

const out = []
for (const [name, value] of Object.entries(headers)) {
  const header = value === null || value === '' || value.includes(' ') || /^(Basic|Bearer)$/.test(value) ? value : `Bearer ${value}`
  const answers = {}
  // The methods whose answer isn't marked as private
  const open = []
  for (const method of Object.keys(METHODS)) {
    // A token for one method says little about the others.
    const its = SERVICE[name.split(',')[0]]
    if (its && name.includes(',') && method !== its) continue
    answers[method.split('.').pop()] = await ask(method, header, open)
  }
  out.push('  ' + JSON.stringify({ name, header, answers, open }))
}
console.log(`{"accounts": ${JSON.stringify(accounts)},\n"pages": ${JSON.stringify(pages)},\n"cases": [\n${out.join(',\n')}\n]}`)
console.error(causes)
