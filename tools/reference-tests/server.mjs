// diamondback as a TestPds of @atproto/dev-env: the program with the settings that the test asks for, the way out that it needs, and as much of the reference's
// `ctx` as somebody outside can know. Whoever asks for more gets an error that begins with LOOKS_INSIDE, by which score.py knows that this test can't be asked of a server.
import { spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'
import { pathToFileURL } from 'node:url'
import { signIn } from './sign-in.mjs'
import { DOMAIN, WayOut, goTo, nameOf, outside, passwordOf, servers } from './way-out.mjs'

const from = (path) => import(pathToFileURL(resolve(process.env.REFERENCE_TESTS, 'packages', path)).href)
const { AtpAgent } = await from('api/dist/index.js')
const { Secp256k1Keypair } = await from('crypto/dist/index.js')
const { Client } = await from('lex/lex-client/dist/index.js')
const { encode: cborEncode } = await from('lex/lex-cbor/dist/index.js')
const { BlobNotFoundError } = await from('repo/dist/index.js')
const { IdResolver } = await from('identity/dist/index.js')
const { ensureValidDid } = await from('syntax/dist/index.js')
const { parseCid } = await from('lex/lex-data/dist/index.js')
const { Subscription } = await from('xrpc-server/dist/index.js')
const plc = await from('pds/node_modules/@did-plc/lib/dist/index.js')
const { ReservedPort } = await from('dev-env/dist/reserve-port.js')

const ADMIN_PASSWORD = 'admin-pass'
const LABELER = 'did:example:labeler'

const inside = (what) => {
  throw new Error(`LOOKS_INSIDE: ${what}`)
}

/** An object whose other members can't be known from outside. */
export function outsideOf(name, known) {
  const allowed = new Set(['then', 'toJSON', 'nodeType', '$$typeof', 'asymmetricMatch', 'constructor', '@@__IMMUTABLE_ITERABLE__@@', '@@__IMMUTABLE_RECORD__@@'])
  return new Proxy(known, {
    get(target, member, receiver) {
      if (member in target || typeof member === 'symbol' || allowed.has(member)) return Reflect.get(target, member, receiver)
      return inside(`${name}.${member}`)
    },
  })
}

/** What a setting of the reference is with us. One that isn't here has no counterpart, and a test that needs it can't be asked. */
const SETTINGS = {
  hostname: () => ({}),
  serviceDid: (did) => ({ DID: did }),
  serviceHandleDomains: (domains) => ({ HANDLE_DOMAINS: domains.filter((one) => one !== '.example').join(',') }),
  inviteRequired: (value) => ({ INVITE_REQUIRED: value }),
  blobUploadLimit: (bytes) => ({ BLOB_LIMIT: bytes }),
  rateLimitsEnabled: (value) => ({ RATE_LIMITS: value }),
  enableDidDocWithSession: (value) => ({ DID_DOC_IN_SESSIONS: value }),
  bskyAppViewCdnUrlPattern: (pattern) => ({ APPVIEW_IMAGES: pattern }),
  bskyAppViewDid: (did, env) => service('APPVIEW', did, env.bskyAppViewUrl, 'bsky_appview'),
  modServiceDid: (did, env) => service('MODERATION', did, env.modServiceUrl, 'atproto_labeler'),
  reportServiceDid: (did, env) => service('REPORTS', did, env.reportServiceUrl, 'atproto_labeler'),
  contactEmailAddress: (value) => ({ CONTACT_EMAIL: value }),
  privacyPolicyUrl: (value) => ({ PRIVACY_URL: value }),
  termsOfServiceUrl: (value) => ({ TERMS_URL: value }),
  recoveryDidKey: (value) => ({ RECOVERY_KEY: value }),
  crawlers: (all) => ({ CRAWLERS: all.map(outside).join(',') }),
  trustedProxies: () => ({ CLIENT_HEADER: 'X-Forwarded-For' }),
}
// These say how the reference does something, or where something is that the way out knows. The server starts without them, and what a test asks of one that it hasn't is a failure.
const NO_MATTER = new Set([
  'version', 'repoBackfillLimitMs', 'inviteInterval', 'inviteEpoch', 'bskyAppViewMaxRequestsPerSecond', 'bskyAppViewMaxConcurrentRequests', 'bskyAppViewMaxQueuedRequests', 'bskyAppViewMaxQueueMs',
  'port', 'socket', 'devMode', 'didPlcUrl', 'bskyAppViewUrl', 'modServiceUrl', 'reportServiceUrl', 'disableSsrfProtection', 'lexiconDidAuthority', 'adminPassword', 'jwtSecret',
  'dataDirectory', 'blobstoreDiskLocation', 'redisScratchAddress', 'emailFromAddress', 'serviceName', 'primaryColor', 'errorColor', 'logoUrl', 'homeUrl', 'supportUrl', 'dpopSecret', 'plcRotationKeyK256PrivateKeyHex',
])
const NO_MATTER_IF = { proxyPreferCompressed: () => true, acceptingImports: (value) => value !== false, spacesMigration: (value) => value === 'off' || value === undefined }

/** `did:example:invalid` is what dev-env calls a service that nobody asks. */
function service(name, did, url, id) {
  if (did.startsWith('did:example:')) return { [name]: `did:web:${name.toLowerCase()}.${DOMAIN}#${id}` }
  return { [name]: `${did}#${id}`, [`${name}_URL`]: outside(url) }
}

function settingsOf(env) {
  const settings = {}
  for (const [name, value] of Object.entries(env)) {
    if (value === undefined || NO_MATTER.has(name)) continue
    if (NO_MATTER_IF[name]?.(value)) continue
    if (!SETTINGS[name]) throw new Error(`NO_COUNTERPART: the setting ${name}`)
    Object.assign(settings, SETTINGS[name](value, env))
  }
  return settings
}

/** What the subject of a mail with a code says that it is for, and the method of the reference's mailer that sends one for that. */
const KINDS = {
  'password reset': 'sendResetPassword',
  'account deletion': 'sendAccountDelete',
  'email confirmation': 'sendConfirmEmail',
  'email update': 'sendUpdateEmail',
  'sign-in': 'sendSignInAuthFactor',
  'PLC update': 'sendPlcOperation',
}

/** The reference's mailer, as its tests watch it: a method for each kind of mail, and a transporter that sends it. */
function mailer() {
  const transporter = { sendMail: async (mail) => mail, use: () => {} }
  const send = (params, options, mail) => transporter.sendMail({ ...mail, ...options })
  return Object.assign(Object.fromEntries(Object.values(KINDS).map((kind) => [kind, send])), { transporter })
}

/** Gives the mailer a mail of ours as the reference would have given it one. */
async function deliver(to, state, mail) {
  // The reference's subject has the name of the service, and ours the server's.
  const subject = mail.subject.replace(state.name, 'Development PDS')
  const [, purpose, token] = /^Your Development PDS (.*) code is (\S+)$/.exec(subject) ?? []
  const handle = /\byour account (\S+) on /.exec(mail.text)?.[1]
  const html = mail.text.split('\n\n').map((part) => `<p>${part}</p>`).join('')
  state.mails.push({ ...mail, subject, purpose, token })
  if (!purpose) return to.transporter.sendMail({ ...mail, subject, html })
  const params = ['password reset', 'sign-in'].includes(purpose) ? { handle, token } : { token }
  await to[KINDS[purpose]](params, { to: mail.to }, { ...mail, subject, html })
}

const running = new Set()
process.once('exit', () => running.forEach((child) => child.kill('SIGKILL')))

export async function create({ socket: given, ...asked }, overrides = {}) {
  // What TestPds has too unless a test says otherwise. Ours takes only an address with https for pictures.
  const env = {
    serviceHandleDomains: ['.test', '.example'],
    bskyAppViewDid: 'did:example:invalid',
    modServiceDid: 'did:example:invalid',
    bskyAppViewCdnUrlPattern: 'https://cdn.appview.com/%s/%s/%s',
    recoveryDidKey: (await Secp256k1Keypair.create()).did(),
    ...asked,
  }
  for (const name of Object.keys(overrides)) {
    if (name !== 'plcRotationKey') throw new Error(`NO_COUNTERPART: the override ${name}`)
  }
  const reserved = given ?? (env.port ? undefined : await ReservedPort.create())
  const port = env.port ?? reserved.port
  const name = nameOf(port)
  const url = `http://localhost:${port}`
  const key = overrides.plcRotationKey ?? (env.plcRotationKeyK256PrivateKeyHex ? await Secp256k1Keypair.import(env.plcRotationKeyK256PrivateKeyHex) : await Secp256k1Keypair.create({ exportable: true }))
  if (typeof key.export !== 'function') throw new Error('NO_COUNTERPART: a rotation key that stays with whoever signs with it')

  // Where a network has several servers, the others are for names below .test2 and .test3. Ours takes no top domain but .test.
  const domains = (env.serviceHandleDomains = env.serviceHandleDomains.map((one) => (/^\.test\d+$/.test(one) ? `${one}.${DOMAIN}` : one)))
  const plcUrl = env.didPlcUrl
  const idResolver = new IdResolver({ plcUrl, fetch: globalThis.fetch })
  const mails = []
  const post = mailer()
  const state = { mails, name }
  const wayOut = new WayOut({
    plcUrl,
    lexiconAuthority: () => cfg.lexicon.didAuthority,
    handle: (handle) => idResolver.handle.resolve(handle),
    mail: (mail) => deliver(post, state, mail),
    // A test that watches who asks for a DID's document, or has nobody get one, does it here.
    lookUp: (did) => idResolver.did.resolve.mock && idResolver.did.resolve(did),
  })
  const egress = await wayOut.start()

  mkdirSync(process.env.DIAMONDBACK_TRIES, { recursive: true })
  const folder = mkdtempSync(join(process.env.DIAMONDBACK_TRIES, 'one-'))
  const log = join(folder, 'log')
  const secret = randomBytes(32).toString('hex')
  const settings = {
    HOSTNAME: name, DATA: join(folder, 'data'), LISTEN: `127.0.0.1:${port}`, EGRESS: `127.0.0.1:${egress}`, PLC_URL: `https://plc.${DOMAIN}`, PLC_WRITES: true, ADMIN_PASSWORD: env.adminPassword ?? ADMIN_PASSWORD,
    SESSION_SECRET: secret, ROTATION_KEY: Buffer.from(await key.export()).toString('hex'), RATE_LIMITS: false, LOOPS: 2, MAIL_FROM: `pds@${name}`, ANY_SERVICE: true, OAUTH: true, SPACES: true, INVITE_REQUIRED: false,
    ...settingsOf(env),
  } // prettier-ignore
  const variables = Object.fromEntries(Object.entries(settings).map(([one, value]) => [`DIAMONDBACK_${one}`, String(value)]))
  await reserved?.[Symbol.asyncDispose]()
  const health = async () => (await fetch(`${url}/xrpc/_health`)).ok
  let child, ended
  const start = async () => {
    const out = openSync(log, 'a')
    const program = (child = spawn(process.env.DIAMONDBACK_BINARY, { env: variables, stdio: ['ignore', out, out] }))
    closeSync(out)
    running.add(program)
    ended = once(program, 'exit').then(() => running.delete(program))
    while (!(await health().catch(() => false))) {
      if (program.exitCode !== null) throw new Error(`diamondback doesn't start: ${readFileSync(log, 'utf8')}`)
      await wait(20)
    }
  }
  const end = async () => {
    child.kill('SIGTERM')
    const slow = setTimeout(() => child.kill('SIGKILL'), 10_000)
    await ended
    clearTimeout(slow)
  }
  await start()

  const admin = { authorization: `Basic ${Buffer.from(`admin:${settings.ADMIN_PASSWORD}`).toString('base64')}` }
  const ask = async (method, query) => {
    const answer = await fetch(`${url}/xrpc/${method}?${new URLSearchParams(query)}`, { headers: admin })
    return answer.ok ? answer.json() : null
  }
  const cfg = outsideOf('cfg', {
    service: { did: settings.DID ?? `did:web:${name}`, publicUrl: `https://${name}`, hostname: name, port, blobUploadLimit: env.blobUploadLimit ?? 5 * 1024 * 1024 },
    identity: { serviceHandleDomains: domains, plcUrl, recoveryDidKey: env.recoveryDidKey ?? null },
    invites: { required: env.inviteRequired ?? false },
    lexicon: { didAuthority: env.lexiconDidAuthority },
    bskyAppView: { url: env.bskyAppViewUrl, did: env.bskyAppViewDid, cdnUrlPattern: env.bskyAppViewCdnUrlPattern },
    oauth: { issuer: `https://${name}` },
    modService: { url: env.modServiceUrl, did: env.modServiceDid },
  })
  const didOf = async (who) => {
    if (who.startsWith('did:')) return who
    const found = await fetch(`${url}/xrpc/com.atproto.identity.resolveHandle?handle=${who}`)
    return found.ok ? (await found.json()).did : null
  }

  /** What needs the account's own session. The way out has seen its password. */
  const as = async (did) => {
    const post = async (method, body, token) => {
      const headers = { 'content-type': 'application/json', ...(token && { authorization: `Bearer ${token}` }) }
      const answer = await fetch(`${url}/xrpc/${method}`, { method: 'POST', headers: body ? headers : { authorization: headers.authorization }, body: body && JSON.stringify(body) })
      if (!answer.ok) throw new Error(`${method}: ${await answer.text()}`)
      return answer.headers.get('content-type') ? answer.json() : {}
    }
    const { accessJwt, email } = await post('com.atproto.server.createSession', { identifier: did, password: passwordOf(port, did) ?? inside(`the password of ${did}`) })
    return { email, accessJwt, post: (method, body) => post(method, body, accessJwt) }
  }
  const recommended = async (did) => {
    const { accessJwt } = await as(did)
    const answer = await fetch(`${url}/xrpc/com.atproto.identity.getRecommendedDidCredentials`, { headers: { authorization: `Bearer ${accessJwt}` } })
    return (await answer.json()).verificationMethods
  }
  const codeFor = async (did, purpose, method) => {
    const before = mails.length
    await (await as(did)).post(method)
    return mails.slice(before).find((mail) => mail.purpose === purpose).token
  }

  // The apps that a test has invented by saying so to the verifier: whom each acts for, and with which permissions. Each of them signs in here, once.
  const verifier = outsideOf('the OAuth verifier', { authenticateRequest: () => inside('whom an app acts for') })
  const apps = new Map()
  const appOf = (did, scope) => {
    const key = `${did} ${scope}`
    if (!apps.has(key)) apps.set(key, signIn({ issuer: `https://${name}`, did, password: passwordOf(port, did) ?? inside(`the password of ${did}`), scope, ask: goTo }))
    return apps.get(key)
  }
  const asApp = async (input, init) => {
    // One that has signed in by itself
    if (!verifier.authenticateRequest.mock) return goTo(input, init)
    const { sub, scope } = await verifier.authenticateRequest()
    const request = new Request(input, input instanceof Request ? init : { duplex: 'half', ...init })
    const headers = new Headers(request.headers)
    headers.delete('authorization')
    const { pathname, search } = new URL(request.url)
    return (await appOf(sub, scope)).fetchHandler(pathname + search, { method: request.method, headers, body: request.method === 'POST' ? await request.arrayBuffer() : undefined })
  }
  servers.set(port, { wayOut, asApp })

  const news = new News(port)
  const ctx = outsideOf('ctx', {
    cfg,
    mailer: outsideOf('ctx.mailer', post),
    idResolver,
    plcClient: new plc.Client(plcUrl),
    plcRotationKey: key,
    // What goes to others without anybody waiting for it.
    backgroundQueue: outsideOf('ctx.backgroundQueue', { processAll: () => wayOut.quiet() }),
    authVerifier: outsideOf('ctx.authVerifier', { oauthVerifier: verifier }),
    oauthProvider: outsideOf('ctx.oauthProvider', {
      // What an app gets that asks for this.
      lexiconManager: outsideOf('ctx.oauthProvider.lexiconManager', { buildTokenScope: async (scope, did) => (await (await appOf(did, `atproto ${scope}`)).getTokenInfo(false)).scope.replace(/^atproto | atproto\b/, '') }),
    }),
    // A test puts one here that can reach the app that it has made. Ours reaches it by the way out.
    clientAttestationVerifier: null,
    sequencer: outsideOf('ctx.sequencer', { curr: () => news.last(), all: () => news.all() }),
    accountManager: outsideOf('ctx.accountManager', {
      getAccount: async (who) => {
        const did = await didOf(who)
        const found = did && (await ask('com.atproto.admin.getAccountInfo', { did }))
        return found ? { ...found, takedownRef: null, emailConfirmedAt: found.emailConfirmedAt ?? null, deactivatedAt: found.deactivatedAt ?? null } : null
      },
      createEmailToken: (did, purpose) => {
        const [subject, method] = { confirm_email: ['email confirmation', 'requestEmailConfirmation'], update_email: ['email update', 'requestEmailUpdate'], delete_account: ['account deletion', 'requestAccountDelete'] }[purpose]
        return codeFor(did, subject, `com.atproto.server.${method}`)
      },
      confirmEmail: async (did, email, token) => (await as(did)).post('com.atproto.server.confirmEmail', { email, token }),
      enableEmailAuthFactor: async ({ did }) => {
        const session = await as(did)
        await session.post('com.atproto.server.updateEmail', { email: session.email, emailAuthFactor: true })
      },
      createAppPassword: async (did, name, privileged) => (await as(did)).post('com.atproto.server.createAppPassword', { name, privileged }),
    }),
    // Blobs as anybody sees them who asks for them.
    blobstore: (did) => {
      const get = (cid) => fetch(`${url}/xrpc/com.atproto.sync.getBlob?${new URLSearchParams({ did, cid })}`, { headers: admin })
      return outsideOf('ctx.blobstore', {
        hasStored: async (cid) => (await get(cid)).ok,
        getBytes: async (cid) => {
          const answer = await get(cid)
          if (!answer.ok) throw new BlobNotFoundError(await answer.text())
          return new Uint8Array(await answer.arrayBuffer())
        },
      })
    },
    actorStore: outsideOf('ctx.actorStore', {
      // The public half is in the DID's document.
      keypair: async (did) => {
        ensureValidDid(did)
        const { signingKey, pds } = await idResolver.did.resolveAtprotoData(did, true)
        // Of an account that is still elsewhere the document has the key from there.
        const key = pds === `https://${name}` ? signingKey : (await recommended(did)).atproto
        return outsideOf('the signing key', { did: () => key })
      },
      kemKeypair: async (did) => {
        const kem = passwordOf(port, did) ? (await recommended(did)).atproto_kem : (await new plc.Client(plcUrl).getDocumentData(did)).verificationMethods.atproto_kem
        return kem && outsideOf('the KEM key', { did: () => kem })
      },
      read: (did, look) =>
        look(
          outsideOf('the actor store', {
            record: outsideOf('its records', {
              getRecord: async (uri, cid) => ask('com.atproto.repo.getRecord', { repo: did, collection: uri.collection, rkey: uri.rkey, ...(cid && { cid }) }),
            }),
            repo: outsideOf('the repository', {
              storage: outsideOf('its storage', {
                getRootDetailed: async () => {
                  const { cid, rev } = await ask('com.atproto.sync.getLatestCommit', { did })
                  return { cid: parseCid(cid), rev }
                },
              }),
              blob: outsideOf('its blobs', { getBlobCids: async () => (await ask('com.atproto.sync.listBlobs', { did, limit: 1000 })).cids }),
            }),
          }),
        ),
    }),
  })

  return new StandIn({ url, port, ctx, admin: admin.authorization, secret, state, log, folder, restart: () => end().then(start), stop: async () => {
    news.close()
    servers.delete(port)
    await end()
    if (!process.env.DIAMONDBACK_KEEP) rmSync(settings.DATA, { recursive: true, force: true })
    await wayOut.stop()
    // Its log stays. The data of all servers would be 17 GB.
    rmSync(join(folder, 'data'), { recursive: true, force: true })
  } }) // prettier-ignore
}

/** The number of the last event, by a reader of the firehose. */
class News {
  constructor(port) {
    this.port = port
  }

  async last() {
    if (!this.reading) {
      this.seq = 0
      this.seen = []
      this.at = Date.now()
      this.stop = new AbortController()
      const reader = new Subscription({ service: `ws://localhost:${this.port}`, method: 'com.atproto.sync.subscribeRepos', validate: (value) => value, getParams: () => ({ cursor: this.seq }), signal: this.stop.signal })
      this.reading = (async () => {
        for await (const event of reader) {
          this.seq = event.seq ?? this.seq
          if (event.seq) this.seen.push({ seq: event.seq, did: event.did ?? event.repo, eventType: event.$type.split('#')[1], event: cborEncode(event), sequencedAt: event.time })
          this.at = Date.now()
        }
      })().catch(() => {})
      await wait(300)
    }
    this.at = Math.max(this.at, Date.now() - 50)
    while (Date.now() - this.at < 150) await wait(25)
    return this.seq || null
  }

  /** All events, as the reference has them in a table. */
  async all() {
    await this.last()
    return this.seen
  }

  close() {
    this.stop?.abort()
  }
}

/** What the tests know as a TestPds. */
export class StandIn {
  constructor(parts) {
    Object.assign(this, parts)
  }

  get server() {
    return inside('server')
  }

  getAgent() {
    const agent = new AtpAgent({ service: this.url })
    agent.configureLabelers([LABELER])
    return agent
  }

  getClient() {
    const client = new Client({ service: this.url })
    client.setLabelers([LABELER])
    return client
  }

  adminAuth() {
    return this.admin
  }

  /** The headers of a message to another server in the name of an account, with a token that the account gets here for itself. */
  async serviceAuth(actor, aud, lxm) {
    const answer = await fetch(`${this.url}/xrpc/com.atproto.server.getServiceAuth?${new URLSearchParams({ aud, lxm })}`, { headers: actor.headers })
    if (!answer.ok) throw new Error(`getServiceAuth: ${await answer.text()}`)
    return { headers: { authorization: `Bearer ${(await answer.json()).token}` } }
  }

  /** Somebody whose key is here and not at a server, to sign a token as the one that signs it. */
  async someoneWithKey() {
    const keypair = await Secp256k1Keypair.create()
    const operation = await plc.signOperation({ type: 'plc_operation', rotationKeys: [keypair.did()], alsoKnownAs: [], verificationMethods: { atproto: keypair.did() }, services: {}, prev: null }, keypair)
    const iss = await plc.didForCreateOp(operation)
    await this.ctx.plcClient.sendOperation(iss, operation)
    return { iss, keypair }
  }

  /** Until the server has told another one of a write in a space, which it does by itself some 30 to 60 seconds after a first time that came to nothing. */
  async triesAgain() {
    const { wayOut } = servers.get(this.port)
    await wayOut.told(wayOut.updates, true, 65_000)
  }

  /** Whether the file of a blob is still there. What nobody names any more goes a moment after the answer. */
  async holds(cid) {
    const all = join(this.folder, 'data/blobs')
    const isThere = () => readdirSync(all).some((account) => existsSync(join(all, account, cid)))
    for (let count = 0; isThere() && count < 100; count++) await wait(10)
    return isThere()
  }

  adminAuthHeaders() {
    return { authorization: this.admin }
  }

  jwtSecretKey() {
    return inside('jwtSecretKey')
  }

  // Nothing is left to do here when an answer has come, but mails go out behind it.
  async processAll() {
    await wait(30)
  }

  close() {
    return (this.closing ??= this.stop())
  }

  [Symbol.asyncDispose]() {
    return this.close()
  }
}
