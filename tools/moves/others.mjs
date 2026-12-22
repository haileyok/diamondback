// Whom the servers in tools/moves/run.py have besides each other: a PLC directory, and somebody who follows the network through its relay as an AppView does.
//
//   node others.mjs REFERENCE DOMAIN          REFERENCE is a built checkout of the reference (github.com/bluesky-social/atproto)
//
// The directory (127.0.0.1:2582) is the reference's own server with an empty database in memory, so it refuses what the real one would. The follower (127.0.0.1:2584) knows nothing
// but what the relay sends and what it then looks up itself: it takes no event that isn't signed with the key of the DID's document, it notices when a commit doesn't follow on the last
// one, and it fetches a repository anew after a #sync. It leaves out those whose DIDs are in the file LARGE. GET /?did=DID says what it thinks of an account, and what was wrong.
import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { resolve } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'
import { pathToFileURL } from 'node:url'

const [, , reference, domain] = process.argv
const from = (path) => import(pathToFileURL(resolve(reference, 'packages', path)).href)
const { validateOperationLog } = await from('dev-env/node_modules/@did-plc/lib/dist/index.js')
const plc = await from('dev-env/node_modules/@did-plc/server/dist/index.js')
const express = (await from('dev-env/node_modules/express/index.js')).default
const { IdResolver } = await from('identity/dist/index.js')
const { Subscription } = await from('xrpc-server/dist/index.js')
const { cborToLexRecord, readCarWithRoot, verifyProofs, verifyRepo } = await from('repo/dist/index.js')

const directory = plc.PlcServer.create({ db: plc.Database.mock() })
const app = express()
// plc.directory renders keys as Multikey. The published server has an older form.
app.get('/:did', async (request, response, next) => {
  try {
    const { did } = request.params
    const log = await directory.ctx.db.opsForDid(did)
    const data = log.length && (await validateOperationLog(did, log))
    if (!data) return next()
    const verificationMethod = Object.entries(data.verificationMethods).map(([id, key]) => ({ id: `${did}#${id}`, type: 'Multikey', controller: did, publicKeyMultibase: key.replace('did:key:', '') }))
    const service = Object.entries(data.services).map(([id, one]) => ({ id: `#${id}`, type: one.type, serviceEndpoint: one.endpoint }))
    const document = { '@context': ['https://www.w3.org/ns/did/v1', 'https://w3id.org/security/multikey/v1'], id: did, alsoKnownAs: data.alsoKnownAs, verificationMethod, service }
    response.set('Access-Control-Allow-Origin', '*').type('application/did+ld+json').send(JSON.stringify(document))
  } catch (error) {
    next(error)
  }
})
app.use(directory.app)
app.listen(2582, '127.0.0.1')

const resolver = new IdResolver({ plcUrl: `https://plc.${domain}` })
const accounts = {}
const account = (did) => (accounts[did] ??= { did, handle: null, status: 'unknown', rev: null, records: {}, events: [], wrong: [] })

async function identity(of) {
  const data = await resolver.did.resolveAtprotoData(of.did, true)
  of.server = data.pds
  // A server that has just been killed doesn't answer for the names below its own.
  for (let tries = 0; tries < 5; tries++) {
    of.handle = (await resolver.handle.resolve(data.handle).catch(() => undefined)) === of.did ? data.handle : 'handle.invalid'
    if (of.handle === data.handle) break
    await wait(1000)
  }
}

/** All of the repository, from the server that the DID's document names. Of one that would take minutes to check only what its last commit is. */
async function fetchAll(of) {
  await identity(of)
  if (process.env.LARGE && (await readFile(process.env.LARGE, 'utf8').catch(() => '')).includes(of.did)) {
    of.rev = (await (await fetch(`${of.server}/xrpc/com.atproto.sync.getLatestCommit?did=${of.did}`)).json()).rev
    return
  }
  const answer = await fetch(`${of.server}/xrpc/com.atproto.sync.getRepo?did=${of.did}`)
  if (!answer.ok) throw new Error(`getRepo: ${await answer.text()}`)
  const car = await readCarWithRoot(new Uint8Array(await answer.arrayBuffer()))
  const key = await resolver.did.resolveAtprotoKey(of.did, true)
  const repo = await verifyRepo(car.blocks, car.root, of.did, key)
  of.rev = repo.commit.rev
  of.records = Object.fromEntries(repo.creates.map((one) => [`${one.collection}/${one.rkey}`, one.cid.toString()]))
}

async function commit(of, event) {
  if (of.rev && event.rev <= of.rev) return
  if (of.rev === null || event.since !== of.rev) {
    // A new account's first commit comes with its #sync.
    if (of.rev !== null) of.wrong.push(`#commit ${event.rev} is since ${event.since}, and here is ${of.rev}`)
    return fetchAll(of)
  }
  const key = await resolver.did.resolveAtprotoKey(of.did)
  const car = await readCarWithRoot(event.blocks)
  for (const op of event.ops) {
    const at = op.path.indexOf('/')
    const claim = { collection: op.path.slice(0, at), rkey: op.path.slice(at + 1), cid: op.action === 'delete' ? null : op.cid }
    if ((await verifyProofs(event.blocks, [claim], of.did, key)).verified.length !== 1) throw new Error(`${op.path} isn't proved`)
    if (op.action === 'delete') delete of.records[op.path]
    else {
      cborToLexRecord(car.blocks.get(op.cid))
      of.records[op.path] = op.cid.toString()
    }
  }
  of.rev = event.rev
}

async function follow() {
  const relay = new Subscription({ service: `wss://relay.${domain}`, method: 'com.atproto.sync.subscribeRepos', validate: (value) => value, maxReconnectSeconds: 1, getParams: () => ({ cursor: 0 }) })
  for await (const event of relay) {
    const kind = event.$type.split('#')[1]
    if (!event.did && !event.repo) continue
    const of = account(event.did ?? event.repo)
    of.events.push(kind === 'account' ? `account ${event.active ? 'active' : event.status}` : kind)
    try {
      if (kind === 'account') of.status = event.active ? 'active' : event.status
      if (kind === 'identity') await identity(of)
      // What came before the one that is here already is old by now.
      if (kind === 'sync' && !(event.rev <= of.rev)) await fetchAll(of)
      if (kind === 'commit') await commit(of, event)
    } catch (error) {
      of.wrong.push(`#${kind}: ${error.message}`)
    }
  }
}

createServer(async (request, response) => {
  const { pathname, searchParams } = new URL(request.url, 'http://here')
  if (pathname === '/xrpc/com.atproto.identity.resolveHandle') {
    // PDSs ask their AppView for handles that aren't theirs to say.
    const found = await resolver.handle.resolve(searchParams.get('handle') ?? '').catch(() => undefined)
    return response.writeHead(found ? 200 : 400, { 'content-type': 'application/json' }).end(JSON.stringify(found ? { did: found } : { error: 'InvalidRequest', message: 'Unable to resolve handle' }))
  }
  const did = searchParams.get('did')
  response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(did ? (accounts[did] ?? null) : Object.keys(accounts)))
}).listen(2584, '127.0.0.1')

console.log('ready')
while (true) {
  await follow().catch((error) => console.log(`the relay: ${error}`))
  await wait(500)
}
