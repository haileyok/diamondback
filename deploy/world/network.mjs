// The PLC directory and an AppView for a rehearsal (deploy/check-connected). In a network that leads nowhere:
//
//	node network.mjs REFERENCE FOLDER          REFERENCE is a built checkout of the reference (github.com/bluesky-social/atproto)
//	node network.mjs REFERENCE --check FOLDER  no network at all: whether the directory's own library takes the operations in a folder of `tools account -plc`
//	node network.mjs REFERENCE --first FILE    nor here: whether the first operation of a DID, which FILE has with its handle and server, is what the reference's server would have written, but for the keys
//
// The directory is the reference's own server with an empty database in memory, so it refuses what the real one would. The AppView is small, but it finds everything out
// as a real one does: it follows the relay and no server, looks each DID up, checks each commit with the reference's code, and answers a request only if its token is good.
// FOLDER/view.json has what it knows, and what was wrong.
import { readFileSync, renameSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [, , reference, ...rest] = process.argv
const from = (path) => import(pathToFileURL(resolve(reference, 'packages', path)).href)

if (rest[0] === '--check') {
  const { validateOperationLog } = await from('dev-env/node_modules/@did-plc/lib/dist/index.js')
  const read = (name) => JSON.parse(readFileSync(join(rest[1], name), 'utf8'))
  const { DID: did, Handle: handle, Host: host } = read('did')
  const [make, server, end] = ['1-make.json', '2-server.json', '3-end.json'].map(read)
  for (const log of [[make], [make, server]]) {
    const data = await validateOperationLog(did, log)
    if (data.alsoKnownAs.join() !== `at://${handle}` || data.services.atproto_pds.endpoint !== `https://${host}`) throw new Error('it says something else than FOLDER/did')
  }
  if ((await validateOperationLog(did, [make, server, end])) !== null) throw new Error('the last one is no end')
  console.log(`${did}: the directory's own library takes the first, the first two, and all three as its end`)
  process.exit()
}

if (rest[0] === '--first') {
  const { createOp, didForCreateOp } = await from('pds/node_modules/@did-plc/lib/dist/index.js')
  const { validateOperationLog } = await from('dev-env/node_modules/@did-plc/lib/dist/index.js')
  const { P256Keypair, Secp256k1Keypair } = await from('pds/node_modules/@atproto/crypto/dist/index.js')
  const { did, operation, handle, pds } = JSON.parse(readFileSync(rest[1], 'utf8'))
  const [signingKey, kemKey, signer] = [await Secp256k1Keypair.create(), await P256Keypair.create(), await Secp256k1Keypair.create()]
  // As packages/pds/src/api/com/atproto/server/createAccount.ts has it.
  const theirs = await createOp({ signingKey: signingKey.did(), kemKey: kemKey.did(), rotationKeys: [signer.did()], handle, pds, signer })
  // Of a key what kind it is, and of a signature how long. The members in one order, as the bytes that count have them in one.
  const kinds = { 'did:key:zQ3s': 'a secp256k1 key', 'did:key:zDna': 'a P-256 key' }
  const plain = (value, name) => {
    if (Array.isArray(value)) return value.map((one) => plain(one))
    if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map((one) => [one, plain(value[one], one)]))
    return name === 'sig' ? `${value.length} letters` : (kinds[String(value).slice(0, 12)] ?? value)
  }
  const [ours, reference] = [operation, theirs.op].map((one) => JSON.stringify(plain(one)))
  if (ours !== reference) throw new Error(`not the same. Ours: ${ours} The reference's: ${reference}`)
  if ((await didForCreateOp(operation)) !== did || !(await validateOperationLog(did, [operation]))) throw new Error('the operation is not that of this DID')
  console.log(ours)
  process.exit()
}

const folder = rest[0]
const VIEW = 'did:web:view.rehearsal.trycloudflare.com'
const RELAY = 'wss://relay.rehearsal.trycloudflare.com'
const DIRECTORY = 'https://directory.rehearsal.trycloudflare.com'
// Whose account isn't on our server, and nobody has it.
const ELSEWHERE = `did:plc:${'e'.repeat(24)}`
const CID = 'bafyreig47t4mjvtol4j5wm4bt5n4bc5cvzg4d5rs4qsgyfverybbxryfsa'
process.env.PLC_PORT = '2582'
await from('dev-env/conformance-plc.mjs')

const { IdResolver } = await from('identity/dist/index.js')
const { Subscription, verifyJwt } = await from('xrpc-server/dist/index.js')
const { cborToLexRecord, readCarWithRoot, verifyProofs } = await from('repo/dist/index.js')

const resolver = new IdResolver({ plcUrl: DIRECTORY })
const actors = {}
const wrong = []
const asked = []
const actor = (did) => (actors[did] ??= { did, handle: null, status: 'unknown', posts: {} })

function save() {
  writeFileSync(join(folder, 'view.json.new'), JSON.stringify({ actors, wrong, asked }))
  renameSync(join(folder, 'view.json.new'), join(folder, 'view.json'))
}

// As packages/sync/src/firehose does it: the handle has to lead back to the DID.
async function identity(did) {
  const data = await resolver.did.resolveAtprotoData(did, true)
  const back = await resolver.handle.resolve(data.handle)
  actor(did).handle = back === did ? data.handle : 'handle.invalid'
  for (const other of Object.values(actors)) {
    if (other.did !== did && other.handle === data.handle) other.handle = 'handle.invalid'
  }
}

async function commit(event) {
  // A relay that comes later has only heard of the account by this.
  if (actor(event.repo).handle === null) await identity(event.repo)
  if (actor(event.repo).status === 'unknown') actor(event.repo).status = 'active'
  const key = await resolver.did.resolveAtprotoKey(event.repo)
  const car = await readCarWithRoot(event.blocks)
  for (const op of event.ops) {
    const at = op.path.indexOf('/')
    const [collection, rkey] = [op.path.slice(0, at), op.path.slice(at + 1)]
    const claim = { collection, rkey, cid: op.action === 'delete' ? null : op.cid }
    const { verified } = await verifyProofs(event.blocks, [claim], event.repo, key)
    if (verified.length !== 1) throw new Error(`${event.repo}/${op.path} isn't proved`)
    const uri = `at://${event.repo}/${op.path}`
    if (op.action === 'delete') delete actor(event.repo).posts[uri]
    else actor(event.repo).posts[uri] = { cid: op.cid.toString(), record: JSON.parse(JSON.stringify(cborToLexRecord(car.blocks.get(op.cid)))) }
  }
}

async function follow() {
  const relay = new Subscription({ service: RELAY, method: 'com.atproto.sync.subscribeRepos', validate: (value) => value, maxReconnectSeconds: 1, getParams: () => ({ cursor: 0 }) })
  for await (const event of relay) {
    try {
      const kind = event.$type.split('#')[1]
      if (kind === 'account') actor(event.did).status = event.active ? 'active' : event.status
      if (kind === 'identity' || (kind === 'account' && event.active)) await identity(event.did)
      if (kind === 'commit') await commit(event)
    } catch (err) {
      wrong.push(`${event.$type} of ${event.did ?? event.repo}: ${err}`)
    }
    save()
  }
}

const find = (who) => Object.values(actors).find((one) => (one.did === who || one.handle === who) && one.status === 'active')
const postsOf = (one) => Object.entries(one.posts).filter(([uri]) => uri.includes('/app.bsky.feed.post/'))
const profile = (one) => {
  const self = one.posts[`at://${one.did}/app.bsky.actor.profile/self`]?.record
  return { did: one.did, handle: one.handle, displayName: self?.displayName ?? '', postsCount: postsOf(one).length, labels: [] }
}

const feedOf = (one) => postsOf(one).map(([uri, { cid, record }]) => ({ post: { uri, cid, record, author: profile(one), indexedAt: new Date().toISOString(), labels: [] } }))

createServer(async (request, response) => {
  const url = new URL(request.url, 'https://view')
  const method = url.pathname.replace('/xrpc/', '')
  const say = (status, body) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body))
  for await (const _ of request);
  // These two take no token. Somebody whose account is elsewhere has one post.
  if (method === 'com.atproto.identity.resolveHandle') {
    const one = url.searchParams.get('handle') === 'elsewhere.rehearsal.trycloudflare.com' ? { did: ELSEWHERE } : find(url.searchParams.get('handle'))
    return one ? say(200, { did: one.did }) : say(400, { error: 'InvalidRequest', message: 'Unable to resolve handle' })
  }
  if (method === 'com.atproto.repo.getRecord') {
    if (url.searchParams.get('repo') !== ELSEWHERE) return say(400, { error: 'InvalidRequest', message: 'Could not locate record' })
    return say(200, { uri: `at://${ELSEWHERE}/app.bsky.feed.post/one`, cid: CID, value: { $type: 'app.bsky.feed.post', text: 'from elsewhere', createdAt: '2026-01-01T00:00:00.000Z' } })
  }
  let who
  try {
    const token = await verifyJwt((request.headers.authorization ?? '').replace('Bearer ', ''), VIEW, method, (did, again) => resolver.did.resolveAtprotoKey(did, again))
    who = token.iss
  } catch (err) {
    asked.push({ method, refused: `${err}` })
    save()
    return say(401, { error: 'AuthenticationRequired', message: `${err}` })
  }
  asked.push({ method, who })
  save()
  if (method === 'app.bsky.feed.getTimeline') return say(200, { feed: Object.values(actors).flatMap(feedOf) })
  if (method === 'app.bsky.notification.listNotifications') return say(200, { notifications: [] })
  if (method === 'app.bsky.notification.registerPush') return response.writeHead(200).end()
  const one = find(url.searchParams.get('actor'))
  if (!one) return say(400, { error: 'InvalidRequest', message: 'Profile not found' })
  if (method === 'app.bsky.actor.getProfile') return say(200, profile(one))
  if (method === 'app.bsky.feed.getAuthorFeed') return say(200, { feed: feedOf(one) })
  say(501, { error: 'MethodNotImplemented', message: method })
}).listen(2584, '127.0.0.1')

// Apps that sign in by OAuth, for `--only apps`. Each path at each of their hosts has a document that is good, so whoever is refused isn't refused because there is none. The one
// at /signs.json has a server that signs, with the key that FOLDER/keys.json has. Whoever comes to the host `leads` is sent on to the AppView, but for a DID's document, which has that
// as the DID's server. `leads9` sends whoever comes to where nobody is, with words in the address that are like a line in the egress proxy's log.
const LEADS = /^leads[0-9]*\.rehearsal\.trycloudflare\.com$/
createServer((request, response) => {
  const host = `https://${request.headers.host}`
  const view = `https://${VIEW.replace('did:web:', '')}`
  const forged = `egress: ${VIEW.replace('did:web:', '')}: NO MORE THAN 600 QUESTIONS GO THERE IN 5 MINUTES FOR did:plc:aaaaaaaaaaaaaaaaaaaaaaaa, and the next may in 4m0s`
  if (request.headers.host.startsWith('leads9.')) return response.writeHead(302, { location: `http://nowhere.test/?${forged}` }).end()
  if (LEADS.test(request.headers.host) && request.url !== '/.well-known/did.json') return response.writeHead(302, { location: `${view}/xrpc/app.bsky.actor.getProfile?actor=somebody` }).end()
  if (LEADS.test(request.headers.host)) {
    const id = `did:web:${request.headers.host}`
    const verificationMethod = [{ id: `${id}#atproto`, type: 'Multikey', controller: id, publicKeyMultibase: readFileSync(join(folder, 'leads.key'), 'utf8') }]
    const service = [{ id: '#atproto_pds', type: 'AtprotoPersonalDataServer', serviceEndpoint: view }]
    return response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ '@context': ['https://www.w3.org/ns/did/v1'], id, verificationMethod, service }))
  }
  const redirect_uris = [`${host}/callback`]
  const document = { client_id: host + request.url, client_name: 'An app', redirect_uris, scope: 'atproto transition:generic', response_types: ['code'] }
  Object.assign(document, { grant_types: ['authorization_code', 'refresh_token'], token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true })
  if (request.url === '/signs.json') Object.assign(document, { token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', jwks_uri: `${host}/keys.json` })
  if (request.url === '/asks-set.json') document.scope = 'atproto include:com.trycloudflare.rehearsal.leads.auth'
  if (request.url === '/asks-view.json') Object.assign(document, { token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', jwks_uri: `${view}/xrpc/app.bsky.actor.getProfile` })
  const body = request.url === '/keys.json' ? readFileSync(join(folder, 'keys.json')) : JSON.stringify(document)
  response.writeHead(200, { 'content-type': 'application/json' }).end(body)
}).listen(2585, '127.0.0.1')

save()
console.log('network: ready')
follow().catch((err) => {
  wrong.push(`the relay: ${err}`)
  save()
})
