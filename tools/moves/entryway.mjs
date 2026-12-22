// A stand-in for what stands before Bluesky's servers at bsky.social: one name for many PDSs, where people sign up and sign in, and where the keys for their DIDs are.
//
//   node entryway.mjs REFERENCE SHARDS          with PDS_... in the environment, as for a PDS of that name, and two keys as hex: JWT_KEY and PLC_KEY
//   node entryway.mjs REFERENCE public          only says what the PDSs have to know of these two keys, as JSON
//
// REFERENCE is a built checkout of the reference (github.com/bluesky-social/atproto). SHARDS is JSON, a list of {url, did, admin}: the PDSs behind it, which are the reference with
// PDS_ENTRYWAY_URL and what belongs to that.
//
// Bluesky's own program isn't public. So this goes by three things that are, and wherever it had to choose, the comment says "a guess":
//
// - what the reference sends to an entryway, and what it takes from one: which methods, with whose token (packages/pds/src). The accounts, their passwords, mails, second factor and the
//   page for apps are the reference's own code too, as it runs without an entryway;
// - https://docs.bsky.app/docs/advanced-guides/entryway: it makes the accounts and sorts them on to PDSs, signs the access tokens, gives the DID document with each session, and forwards most
//   requests that somebody makes with a session;
// - https://atproto.com/blog/repo-export (the note of August 2026): com.atproto.sync requests to it "do not return a repository".
import { createPrivateKey } from 'node:crypto'
import { resolve } from 'node:path'
import { Readable } from 'node:stream'
import { pathToFileURL } from 'node:url'

const [, , reference, behind] = process.argv
const from = (path) => import(pathToFileURL(resolve(reference, 'packages', path)).href)
const express = (await from('pds/node_modules/express/index.js')).default
const cors = (await from('pds/node_modules/cors/lib/index.js')).default
const jose = await from('pds/node_modules/jose/dist/node/esm/index.js')
const plc = await from('pds/node_modules/@did-plc/lib/dist/index.js')
const { Secp256k1Keypair } = await from('crypto/dist/index.js')
const { parseCid } = await from('lex/lex-data/dist/index.js')
const { getDidKeyFromMultibase, getPds } = await from('identity/dist/index.js')
const { getVerificationMaterial } = await from('common-web/dist/did-doc.js')
const { AuthRequiredError, InvalidRequestError, XRPCError, createServiceJwt, verifyJwt } = await from('xrpc-server/dist/index.js')
const { AccessTokenMode, JoseKey, OAuthProvider } = await from('oauth/oauth-provider/dist/oauth-provider.js')
const { oauthMiddleware } = await from('oauth/oauth-provider/dist/oauth-middleware.js')
const { AppContext, envToCfg, envToSecrets, readEnv } = await from('pds/dist/index.js')
const { OAuthStore } = await from('pds/dist/account-manager/oauth-store.js')
const accountRows = await from('pds/dist/account-manager/helpers/account.js')
const { formatAccountStatus } = await from('pds/dist/account-manager/account-manager.js')
const { formatScope } = await from('pds/dist/account-manager/helpers/auth.js')

const signer = await Secp256k1Keypair.import(process.env.JWT_KEY, { exportable: true })
const rotation = await Secp256k1Keypair.import(process.env.PLC_KEY)
if (behind === 'public') {
  console.log(JSON.stringify({ jwt: signer.publicKeyStr('hex'), plc: rotation.did() }))
  process.exit()
}

const shards = JSON.parse(behind)
const env = readEnv()
const cfg = envToCfg(env)
const ctx = await AppContext.fromConfig(cfg, envToSecrets(env))
const { accountManager, mailer, plcClient, idResolver } = ctx
const URL_HERE = cfg.service.publicUrl
const DID = cfg.service.did
const domain = cfg.identity.serviceHandleDomains[0]

// ---- Keys and tokens

const jwk = await (async () => {
  const { secp256k1 } = await from('pds/node_modules/@noble/curves/secp256k1.js')
  const all = Buffer.from(secp256k1.getPublicKey(Buffer.from(process.env.JWT_KEY, 'hex'), false))
  const text = (bytes) => bytes.toString('base64url')
  return { kty: 'EC', crv: 'secp256k1', d: text(Buffer.from(process.env.JWT_KEY, 'hex')), x: text(all.subarray(1, 33)), y: text(all.subarray(33)) }
})()
const key = createPrivateKey({ format: 'jwk', key: jwk })

const HOUR = 3600
const token = (typ, claims, subject, audience, seconds) =>
  new jose.SignJWT(claims).setProtectedHeader({ alg: 'ES256K', typ }).setSubject(subject).setAudience(audience).setIssuedAt().setExpirationTime(Math.floor(Date.now() / 1000) + seconds).sign(key)

/** The refresh tokens that are good: whose, and with which scope. */
const sessions = new Map()

async function session(user, scope, isWhole = true) {
  const id = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString('base64url')
  sessions.set(id, { did: user.did, scope })
  const { active, status } = formatAccountStatus(user)
  return {
    accessJwt: await token('at+jwt', { scope }, user.did, shardOf(user.did).did, 2 * HOUR),
    refreshJwt: await token('refresh+jwt', { scope: 'com.atproto.refresh', jti: id }, user.did, DID, 90 * 24 * HOUR),
    ...(isWhole && (await describe(user))),
    active,
    ...(status && { status }),
  }
}

async function describe(user) {
  const { active, status } = formatAccountStatus(user)
  // As at the reference it may be an hour old, and so may the key by which a request of a PDS is looked at (`keyOf`). After somebody has moved away both are the old ones for a while. A guess.
  const didDoc = await idResolver.did.resolve(user.did).catch(() => undefined)
  return { did: user.did, didDoc: didDoc ?? undefined, handle: user.handle, email: user.email ?? undefined, emailConfirmed: !!user.emailConfirmedAt, emailAuthFactor: !!user.emailAuthFactorAt, active, ...(status && { status }) }
}

/** Where each account is. */
const homes = new Map()
const shardOf = (did) => homes.get(did) ?? shards[0]
const all = { includeDeactivated: true, includeTakenDown: true }

/** The signing key in a DID's document. */
async function keyOf(issuer, isFresh) {
  const document = await idResolver.did.resolve(issuer, isFresh)
  const material = document && getVerificationMaterial(document, 'atproto')
  const found = material && getDidKeyFromMultibase(material)
  if (!found) throw new AuthRequiredError(`no key for ${issuer}`)
  return found
}

/** Who asks: with a session of ours, or a PDS behind us in the name of an account, with the account's signing key. */
async function asker(request, nsid, isRefresh = false) {
  const bearer = request.headers.authorization?.match(/^Bearer (.+)$/)?.[1]
  if (!bearer) throw new AuthRequiredError('Authentication Required', 'AuthMissing')
  const { typ } = jose.decodeProtectedHeader(bearer)
  if (typ !== 'at+jwt' && typ !== 'refresh+jwt') return { did: (await verifyJwt(bearer, DID, nsid, keyOf)).iss, isWhole: true }
  const { payload } = await jose.jwtVerify(bearer, key, { typ: isRefresh ? 'refresh+jwt' : 'at+jwt' }).catch((error) => {
    throw new InvalidRequestError(error.code === 'ERR_JWT_EXPIRED' ? 'Token has expired' : 'Token could not be verified', error.code === 'ERR_JWT_EXPIRED' ? 'ExpiredToken' : 'InvalidToken')
  })
  return { did: payload.sub, id: payload.jti, isWhole: payload.scope === 'com.atproto.access' || payload.scope === 'com.atproto.takendown' }
}

async function owner(request, nsid) {
  const { did, isWhole } = await asker(request, nsid)
  if (!isWhole) throw new InvalidRequestError('Bad token scope', 'InvalidToken')
  const user = await accountManager.getAccount(did, all)
  if (!user) throw new InvalidRequestError('account not found')
  return user
}

// ---- To the PDSs

async function call(shard, nsid, body, headers = {}) {
  const answer = await fetch(`${shard.url}/xrpc/${nsid}`, { method: body === undefined ? 'GET' : 'POST', headers: { ...(body && { 'content-type': 'application/json' }), ...headers }, body: body && JSON.stringify(body) })
  const text = await answer.text()
  const said = text && answer.headers.get('content-type')?.includes('json') ? JSON.parse(text) : {}
  if (!answer.ok) throw new XRPCError(answer.status, said.message ?? text, said.error)
  return said
}
const asAdmin = (shard, nsid, body) => call(shard, nsid, body, { authorization: `Basic ${Buffer.from(`admin:${shard.admin}`).toString('base64')}` })

const setStatus = (user, isOff) =>
  asAdmin(shardOf(user.did), 'com.atproto.admin.updateSubjectStatus', { subject: { $type: 'com.atproto.admin.defs#repoRef', did: user.did }, deactivated: { applied: isOff } })

/** A request as it came, with the client's address in a token of ours, or the PDS would count all of them as one client's. */
async function pass(request, response, shard) {
  const now = Math.floor(Date.now() / 1000)
  const relay = await new jose.SignJWT({ client_ip: request.ip.replace(/^::ffff:/, '') }).setProtectedHeader({ alg: 'ES256K', typ: 'JWT' }).setIssuer(DID).setAudience(shard.did).setIssuedAt(now).setExpirationTime(now + 60).sign(key)
  const headers = Object.fromEntries(['authorization', 'content-type', 'content-length', 'atproto-proxy', 'atproto-accept-labelers', 'accept-language'].filter((name) => request.headers[name]).map((name) => [name, request.headers[name]]))
  const answer = await fetch(shard.url + request.originalUrl, { method: request.method, headers: { ...headers, 'x-entryway-relay': relay }, ...(request.method === 'POST' && { body: Readable.toWeb(request), duplex: 'half' }) })
  response.status(answer.status)
  for (const [name, value] of answer.headers) if (!['transfer-encoding', 'content-encoding', 'content-length', 'connection'].includes(name) && !name.startsWith('access-control-')) response.setHeader(name, value)
  if (answer.body) Readable.fromWeb(answer.body).pipe(response)
  else response.end()
}

// ---- The methods

let made = 0
const methods = {
  'com.atproto.server.describeServer': () => ({ did: DID, availableUserDomains: [domain], inviteCodeRequired: false, phoneVerificationRequired: true, links: {}, contact: {} }),

  'com.atproto.server.createAccount': async ({ body: { did: known, handle, email, password } }) => {
    // https://atproto.com/blog/incoming-migration: who has never had an account there can't move in, and who has had one signs in to that. What the real one says then is a guess.
    if (known) throw new InvalidRequestError('Only accounts that began here can come back. Sign in to yours')
    const shard = shards[made++ % shards.length]
    const { signingKey } = await call(shard, 'com.atproto.server.reserveSigningKey', {})
    const { kemKey } = await call(shard, 'com.atproto.server.reserveKemKey', {})
    const { did, op } = await plc.createOp({ signingKey, kemKey, rotationKeys: [rotation.did()], handle, pds: shard.url, signer: rotation })
    const authorization = `Bearer ${await createServiceJwt({ iss: DID, aud: shard.did, lxm: 'com.atproto.server.createAccount', keypair: signer })}`
    await call(shard, 'com.atproto.server.createAccount', { did, handle, plcOp: op }, { authorization })
    homes.set(did, shard)
    const { cid, rev } = await call(shard, `com.atproto.sync.getLatestCommit?did=${did}`)
    await accountManager.createAccount({ did, handle, email, password, repoCid: parseCid(cid), repoRev: rev, kemPublished: true })
    return session(await accountManager.getAccount(did, all), 'com.atproto.access')
  },

  'com.atproto.server.createSession': async ({ body }) => {
    const { user, appPassword, isSoftDeleted } = await accountManager.login({ identifier: body.identifier, password: body.password, authFactorToken: body.authFactorToken })
    if (isSoftDeleted && !body.allowTakendown) throw new AuthRequiredError('Account has been taken down', 'AccountTakedown')
    return session(user, formatScope(appPassword, isSoftDeleted))
  },

  'com.atproto.server.getSession': async ({ request, nsid }) => describe(await accountManager.getAccount((await asker(request, nsid)).did, all)),

  'com.atproto.server.refreshSession': async ({ request, nsid }) => {
    const { id } = await asker(request, nsid, true)
    const known = sessions.get(id)
    if (!known) throw new InvalidRequestError('Token has been revoked', 'ExpiredToken')
    // The one before is good for a while longer at the reference, as an answer may get lost.
    setTimeout(() => sessions.delete(id), 60_000).unref()
    return session(await accountManager.getAccount(known.did, all), known.scope)
  },

  'com.atproto.server.deleteSession': async ({ request, nsid }) => void sessions.delete((await asker(request, nsid, true)).id),

  'com.atproto.server.createAppPassword': async ({ request, nsid, body }) => accountManager.createAppPassword((await owner(request, nsid)).did, body.name, body.privileged ?? false),

  'com.atproto.server.requestEmailConfirmation': async ({ request, nsid }) => void (await accountManager.requestEmailConfirmation((await owner(request, nsid)).did)),
  'com.atproto.server.confirmEmail': async ({ request, nsid, body }) => void (await accountManager.confirmEmail((await owner(request, nsid)).did, body.email, body.token)),
  'com.atproto.server.updateEmail': async ({ request, nsid, body }) => {
    const { did } = await owner(request, nsid)
    if (body.emailAuthFactor) await accountManager.enableEmailAuthFactor({ did })
    else throw new InvalidRequestError('only the second factor can be turned on here')
  },

  'com.atproto.server.deactivateAccount': async ({ request, nsid, body }) => {
    const user = await owner(request, nsid)
    await setStatus(user, true)
    await accountRows.deactivateAccount(accountManager.db, user.did, body?.deleteAfter ?? null)
  },
  'com.atproto.server.activateAccount': async ({ request, nsid }) => {
    const user = await owner(request, nsid)
    // The PDS looks whether the DID names it.
    await setStatus(user, false)
    await accountRows.activateAccount(accountManager.db, user.did, { includeDeactivated: true })
  },

  'com.atproto.identity.requestPlcOperationSignature': async ({ request, nsid }) => {
    const user = await owner(request, nsid)
    await mailer.sendPlcOperation({ token: await accountManager.createEmailToken(user.did, 'plc_operation') }, { to: user.email })
  },
  'com.atproto.identity.signPlcOperation': async ({ request, nsid, body }) => {
    const { did } = await owner(request, nsid)
    if (!body.token) throw new InvalidRequestError('email confirmation token required to sign PLC operations')
    await accountManager.assertValidEmailTokenAndCleanup(did, 'plc_operation', body.token)
    const last = await plcClient.getLastOp(did)
    const names = ['rotationKeys', 'alsoKnownAs', 'verificationMethods', 'services']
    return { operation: await plc.createUpdateOp(last, rotation, (before) => ({ ...before, ...Object.fromEntries(names.filter((name) => body[name]).map((name) => [name, body[name]])) })) }
  },

  'com.atproto.identity.updateHandle': async ({ request, nsid, body }) => {
    const { did } = await owner(request, nsid)
    await plcClient.updateHandle(did, rotation, body.handle)
    await asAdmin(shardOf(did), 'com.atproto.admin.updateAccountHandle', { did, handle: body.handle })
    await accountManager.updateAccountHandle(did, body.handle)
  },

  'com.atproto.identity.resolveHandle': async ({ query }) => {
    const did = query.handle?.endsWith(domain) ? (await accountManager.getAccount(query.handle))?.did : await idResolver.handle.resolve(query.handle)
    if (!did) throw new InvalidRequestError('Unable to resolve handle')
    return { did }
  },
}

// ---- The server

/** The page for apps has everybody's PDS as the audience of the tokens, and signs them with the key that the PDSs know. */
class Store extends OAuthStore {
  async buildAccount(row) {
    return { ...(await super.buildAccount(row)), pds: shardOf(row.did).did }
  }
}
const provider = new OAuthProvider({
  issuer: URL_HERE,
  keyset: [await JoseKey.fromKeyLike(key, undefined, 'ES256K')],
  store: new Store(accountManager, ctx.actorStore, { build: () => undefined }, ctx.backgroundQueue, mailer, ctx.sequencer, plcClient, rotation, URL_HERE, null),
  dpopSecret: envToSecrets(env).dpopSecret,
  inviteCodeRequired: false,
  availableUserDomains: [domain],
  branding: cfg.oauth.provider.branding,
  plcDirectoryUrl: cfg.identity.plcUrl,
  safeFetch: ctx.safeFetch,
  accessTokenMode: AccessTokenMode.stateless,
  metadata: { protected_resources: shards.map((one) => one.url) },
})

const app = express()
app.set('trust proxy', 'loopback')
app.use(oauthMiddleware(provider, { onError: (_request, _response, error, message) => console.log(message, error) }))
app.use(cors({ maxAge: 86400 }))
app.get('/xrpc/_health', (_, response) => response.json({ version: 'a stand-in' }))
app.get('/.well-known/atproto-did', async (request, response) => {
  const user = await accountManager.getAccount(request.hostname).catch(() => null)
  user ? response.type('text/plain').send(user.did) : response.status(404).send('User not found')
})
app.all('/xrpc/:nsid', async (request, response) => {
  const { nsid } = request.params
  try {
    const method = methods[nsid]
    if (method) {
      const text = request.method === 'POST' ? Buffer.concat(await request.toArray()).toString() : ''
      const said = await method({ request, nsid, query: request.query, body: text ? JSON.parse(text) : undefined })
      return said ? response.json(said) : response.status(200).end()
    }
    // What the real one says to these is a guess. That it gives no repository isn't.
    if (nsid.startsWith('com.atproto.sync.')) throw new XRPCError(501, 'Method Not Implemented', 'MethodNotImplemented')
    if (request.headers.authorization) return await pass(request, response, shardOf((await asker(request, nsid)).did))
    const who = request.query.repo ?? request.query.did
    const user = who && (await accountManager.getAccount(who, all))
    if (!user) throw new AuthRequiredError('Authentication Required', 'AuthMissing')
    await pass(request, response, shardOf(user.did))
  } catch (error) {
    const { type, payload } = XRPCError.fromError(error)
    if (type >= 500 && type !== 501) console.log(nsid, error)
    if (!response.headersSent) response.status(type).json(payload)
  }
})
app.listen(cfg.service.port, '127.0.0.1', () => console.log(`${URL_HERE} is before ${shards.map((one) => one.url).join(' and ')}`))
