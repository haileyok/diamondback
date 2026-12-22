// The scenes of spaces.py, and whoever keeps a copy of a space there.
//
//   node spaces.mjs REFERENCE DOMAIN PORT      PORT is where https://copies.DOMAIN leads to
//
// What people do goes to their servers as any app sends it. The one with the copy is @atproto/lex-space as it is published: it gets its credential with a delegation of Dave's, hears of writes at
// an address of its own, reads each writer's operations since the last time, and the whole repository if that doesn't lead to the commit.
import { createServer } from 'node:http'
import { resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as wait } from 'node:timers/promises'
import { pathToFileURL } from 'node:url'
import { isDeepStrictEqual } from 'node:util'

const [, , reference, domain, port] = process.argv
const from = (path) => import(pathToFileURL(resolve(reference, 'packages', path)).href)
const { SpaceReader, delegationTokenProviderFor } = await from('lex/lex-space/dist/index.js')
const { l } = await from('lex/lex-schema/dist/index.js')
const { createDidResolver } = await from('pds/node_modules/@atproto-labs/did-resolver/dist/index.js')
const { readSpaceMetaStar } = await from('space/dist/index.js')

const TYPE = 'com.example.forum'
const NOTE = 'com.example.note'
const FORUM = l.space('any', TYPE, [l.record('any', NOTE, l.object({ text: l.string() }))])
const COPIES = `https://copies.${domain}`
const S = 'com.atproto.space.'
const M = 'com.atproto.memberspace.'
const A = 'com.atproto.server.'
const I = 'com.atproto.identity.'

// ---- What only the program around this can do

const lines = createInterface({ input: process.stdin })[Symbol.asyncIterator]()
const say = (said) => process.stdout.write(`${JSON.stringify(said)}\n`)
let turn = Promise.resolve()
const ask = (what, ...words) =>
  (turn = turn.then(async () => {
    say({ do: what, with: words })
    return JSON.parse((await lines.next()).value).is
  }))

// ---- Checks

let checks = 0
let wrong = []
const text = (value) => JSON.stringify(value, (_, one) => (one instanceof Uint8Array ? Buffer.from(one).toString('hex') : one))?.slice(0, 700)
function is(what, found, expected = true) {
  checks++
  if (!isDeepStrictEqual(found, expected)) wrong.push(`${what}: ${text(found)}, and not ${text(expected)}`)
}

/** What `look` gives as soon as it is so. After that time whatever it gives then. */
async function soon(look, isSo = Boolean, seconds = 20) {
  const until = Date.now() + seconds * 1000
  while (true) {
    const found = await look().catch((error) => error)
    if (isSo(found) || Date.now() > until) return found
    await wait(100)
  }
}

/** Whether a method refuses, and with which error. */
const refusal = (asked) => asked.then(() => 'nothing', (error) => error.error ?? `${error}`)

// ---- People and their servers

class Refused extends Error {
  constructor(status, body, method) {
    super(`${method}: ${status} ${text(body)}`)
    this.status = status
    this.error = body?.error
  }
}

async function xrpc(server, method, { query, body, headers, kind } = {}) {
  const url = new URL(`/xrpc/${method}`, `https://${server}.${domain}`)
  for (const [name, value] of Object.entries(query ?? {})) if (value !== undefined) url.searchParams.set(name, value)
  const isFile = body instanceof Uint8Array
  const sent = body === undefined ? {} : { method: 'POST', body: body === null ? undefined : isFile ? body : JSON.stringify(body) }
  const answer = await fetch(url, { ...sent, headers: { ...(body && { 'content-type': kind ?? 'application/json' }), ...headers } })
  const isJson = answer.headers.get('content-type')?.startsWith('application/json')
  const got = isJson ? await answer.json() : new Uint8Array(await answer.arrayBuffer())
  if (!answer.ok) throw new Refused(answer.status, got, method)
  return isJson || !got.length ? got : { bytes: got, kind: answer.headers.get('content-type') }
}

class Person {
  constructor(name, server) {
    Object.assign(this, { name, server, email: `${name}@mail.${domain}`, password: `the password of ${name}` })
  }

  static async signUp(name, server) {
    const person = new Person(name, server)
    return person.is(await xrpc(server, `${A}createAccount`, { body: person.account() }))
  }

  account() {
    return { handle: `${this.name}.${this.server}.${domain}`, email: this.email, password: this.password }
  }

  is({ did, accessJwt }) {
    this.did = did
    this.headers = { authorization: `Bearer ${accessJwt}` }
    return this
  }

  get(method, query) {
    return xrpc(this.server, method, { query, headers: this.headers })
  }

  post(method, body, more) {
    return xrpc(this.server, method, { body, headers: this.headers, ...more })
  }

  write(space, rkey, words, more) {
    return this.post(`${S}putRecord`, { space, repo: this.did, collection: NOTE, rkey, record: { $type: NOTE, text: words, ...more } })
  }

  /** All that their own server has of theirs in the space, by its own list. */
  async records(space) {
    const all = {}
    let cursor
    do {
      const page = await this.get(`${S}listRecords`, { space, repo: this.did, limit: 7, cursor })
      for (const one of page.records) all[`${one.collection}/${one.rkey}`] = one.cid
      cursor = page.cursor
    } while (cursor)
    return all
  }

  commit(space) {
    return this.get(`${S}getLatestCommit`, { space, repo: this.did }).then(({ commit }) => commit)
  }

  /** Until the server answers again, which may be another process by then. */
  async insist(what) {
    for (let count = 0; ; count++) {
      try {
        return await what()
      } catch (error) {
        if (count === 200 || (error instanceof Refused && error.status < 500)) throw error
        await wait(100)
      }
    }
  }
}

// ---- The copy

const resolver = () => createDidResolver({ plcDirectoryUrl: `https://plc.${domain}` })

class Copy {
  static all = new Map()

  /** `reader` is the one whose server delegates. */
  constructor(space, reader) {
    this.space = space
    this.token = `for ${Copy.all.size}`
    this.notices = []
    this.repos = new Map()
    this.kinds = []
    this.rev = undefined
    Copy.all.set(this.token, this)
    const agent = { did: reader.did, fetchHandler: (path, init) => fetch(new URL(path, `https://${reader.server}.${domain}`), { ...init, headers: { ...Object.fromEntries(new Headers(init.headers)), ...reader.headers } }) }
    this.reader = SpaceReader.openSpace(FORUM, space, {
      didResolver: resolver(),
      delegationTokenProvider: delegationTokenProviderFor(agent),
      notifyRegistrationProvider: async () => ({ endpoint: COPIES, token: this.token }),
    })
  }

  /** Brings one writer's repository up to date. */
  async pull(did) {
    const known = this.repos.get(did)
    const pulled = await this.reader.pullRepo({ repo: did, head: known?.head, lookup: (collection, rkey) => known?.records.get(`${collection}/${rkey}`)?.cid })
    this.kinds.push(pulled.type)
    if (pulled.type === 'empty') return void this.repos.delete(did)
    const records = pulled.type === 'changes' ? known.records : new Map()
    for (const one of pulled.type === 'changes' ? pulled.changes : pulled.records) {
      if (one.cid) records.set(`${one.collection}/${one.rkey}`, { cid: one.cid, record: one.record })
      else records.delete(`${one.collection}/${one.rkey}`)
    }
    this.repos.set(did, { head: pulled.head, records })
  }

  /** What there is since the last time, by the authority's list. */
  async catchUp() {
    const newest = new Map()
    for await (const one of this.reader.writers({ cursor: this.rev, limit: 2 })) {
      newest.set(one.repo, one)
      this.rev = one.spaceRev
    }
    for (const one of newest.values()) {
      if (one.$type.endsWith('#repoRemoved')) this.repos.delete(one.repo)
      else if (this.repos.get(one.repo)?.head.rev !== one.repoRev) await this.pull(one.repo)
    }
  }

  has(did) {
    return Object.fromEntries([...(this.repos.get(did)?.records ?? [])].map(([path, { cid }]) => [path, cid.toString()]))
  }
}

createServer(async (asked, answer) => {
  const parts = []
  for await (const part of asked) parts.push(part)
  const body = JSON.parse(Buffer.concat(parts).toString() || '{}')
  const copy = Copy.all.get(body.token)
  const say = (status, said) => answer.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(said))
  if (!copy || body.space !== copy.space) return say(400, { error: 'InvalidToken' })
  if (asked.url.endsWith('/com.atproto.space.confirmRegistration')) return say(200, { challenge: body.challenge })
  copy.notices.push(body.update)
  say(200, {})
}).listen(Number(port), '127.0.0.1')

/** The copy, the authority's list and what each writer hears from their own server are the same. `moved`: whose repository has just come with a file. It has a new rev by that and nothing else
 * new, and the list has that with the next write. */
async function agree(when, copy, writers, { seconds, moved } = {}) {
  const { space, reader } = copy
  const commits = new Map()
  const { repos } = moved ? (await reader.listWriters()).body : {}
  for (const one of writers) {
    const commit = await one.commit(space)
    const before = one === moved && repos.find((other) => other.repo === one.did)?.repoRev
    is(`${when}: a new rev for ${one.name}`, before ? before < commit.rev : false, one === moved)
    commits.set(one.did, before ? { ...commit, rev: before } : commit)
  }
  const listed = await soon(
    async () => {
      const all = new Map()
      for await (const one of reader.writers()) all.set(one.repo, one.$type.endsWith('#repoWrite') ? [one.repoRev, Buffer.from(one.data).toString('base64').replace(/=+$/, '')] : undefined)
      return Object.fromEntries([...all].filter(([, one]) => one).sort())
    },
    (found) => isDeepStrictEqual(found, expected()),
    seconds,
  )
  function expected() {
    return Object.fromEntries([...commits].map(([did, commit]) => [did, [commit.rev, commit.data.$bytes.replace(/=+$/, '')]]).sort())
  }
  is(`${when}: the authority's list`, listed, expected())
  await copy.catchUp()
  for (const one of writers) {
    const theirs = await one.records(space)
    is(`${when}: the copy of ${one.name}'s records`, copy.has(one.did), theirs)
    is(`${when}: the rev of ${one.name}'s copy`, copy.repos.get(one.did)?.head.rev, commits.get(one.did).rev)
    // All of it once more in one file, whose commit has a MAC
    const whole = await reader.getRepoSnapshot({ repo: one.did })
    is(`${when}: ${one.name}'s repository as a file`, Object.fromEntries(whole.records.map((record) => [`${record.collection}/${record.rkey}`, record.cid.toString()])), theirs)
  }
}

/** What the copy was told, in the space's order. A notice says what was before it, so whoever gets it knows whether there was something else in between. */
function chain(copy) {
  const all = copy.notices.filter((one) => one.spaceRev).toSorted((one, other) => (one.spaceRev < other.spaceRev ? -1 : 1))
  is('each notice says what was before it', all.slice(1).filter((one, at) => !(one.prevSpaceRev >= all[at].spaceRev && one.prevSpaceRev < one.spaceRev)), [])
  return all
}

/** Whether the copy was told of this writer since that rev, or of something later that shows that it has missed one: ours sends only the newest that waits of each writer, and then the copy asks for the list. */
function tellsOf(copy, since, writer, kind = '') {
  const all = chain(copy)
  return all.some((one) => one.repo === writer.did && one.$type.endsWith(kind)) || all.some((one, at) => one.prevSpaceRev !== (at ? all[at - 1].spaceRev : since))
}

// ---- An account that moves, and its spaces with it

async function move(person, to) {
  const old = Object.assign(new Person(person.name, person.server), { did: person.did, headers: person.headers })
  const at = new Person(person.name, to)
  if (person.before === to) at.is(await xrpc(to, `${A}createSession`, { body: { identifier: person.did, password: person.password } }))
  else {
    const { did: aud } = await xrpc(to, `${A}describeServer`)
    const { token } = await old.get(`${A}getServiceAuth`, { aud, lxm: `${A}createAccount` })
    at.is(await xrpc(to, `${A}createAccount`, { body: { ...at.account(), did: person.did }, headers: { authorization: `Bearer ${token}` } }))
  }
  await at.post('com.atproto.repo.importRepo', (await old.get('com.atproto.sync.getRepo', { did: old.did })).bytes, { kind: 'application/vnd.ipld.car' })
  const { spaces } = await old.get(`${S}listSpaces`, { limit: 100 })
  const metas = []
  for (const { space } of spaces.filter((one) => one.space.startsWith(`at:space/${old.did}/`))) {
    const { bytes, kind } = await old.get(`${S}exportSpaceMeta`, { space })
    await at.post(`${S}importSpaceMeta`, bytes, { kind })
    metas.push([space, bytes])
  }
  for (const { space, repoRev } of spaces) {
    if (!repoRev) continue
    const { bytes, kind } = await old.get(`${S}getRepo`, { space, repo: old.did })
    await at.post(`${S}importRepo`, bytes, { kind })
    for (const cid of (await old.get(`${S}listBlobs`, { space, repo: old.did })).cids) {
      const blob = await old.get(`${S}getBlob`, { space, repo: old.did, cid })
      await at.post('com.atproto.repo.uploadBlob', blob.bytes, { kind: blob.kind })
    }
  }
  const before = await ask('last mail')
  await old.post(`${I}requestPlcOperationSignature`, null)
  const { operation } = await old.post(`${I}signPlcOperation`, { ...(await at.get(`${I}getRecommendedDidCredentials`)), token: await ask('code', old.email, before) })
  await at.post(`${I}submitPlcOperation`, { operation })
  await at.post(`${A}activateAccount`, null)
  await old.post(`${A}deactivateAccount`, {})
  Object.assign(person, { server: to, headers: at.headers, before: old.server })
  return metas
}

const metaOf = async (bytes) => {
  const { members, writers, ...rest } = await readSpaceMetaStar([bytes])
  return { ...rest, members, writers }
}

// ---- The scenes

const scenes = []
const scene = (name, run) => scenes.push([name, run])

for (const [home, away] of [['ours', 'theirs'], ['theirs', 'ours']]) {
  const names = { ours: 'our server', theirs: 'the reference' }
  const world = {}
  const at = (what) => `${names[home]} has the authority: ${what}`

  scene(at('writes at both'), async () => {
    const tag = home === 'ours' ? 'a' : 'b'
    for (const [name, server] of [['alice', home], ['carol', home], ['bob', away], ['dave', away]]) world[name] = await Person.signUp(`${name}-${tag}`, server)
    const { alice, bob, carol, dave } = world
    const { space } = await alice.post(`${S}createSpace`, { spaceType: TYPE, skey: 'main', policy: { $type: `${M}policy`, publishPolicy: true, publishMembers: true } })
    world.space = space
    const members = [{ did: bob.did, read: true, write: true }, { did: carol.did, read: true, write: true }, { did: dave.did, read: true, write: false }]
    await alice.post(`${M}putMembers`, { space, members })
    const copy = (world.copy = new Copy(space, dave))
    await copy.reader.authorize()
    for (const one of [alice, bob, carol]) for (let count = 0; count < 5; count++) await one.write(space, `n${count}`, `${count} of ${one.name}`)
    await agree('five each', copy, [alice, bob, carol])
    // Dave may read, and doesn't count as a writer.
    await dave.write(space, 'n', 'of somebody who only reads')
    await alice.write(space, 'more', 'and more')
    await agree('after somebody who may not', copy, [alice, bob, carol])
    await soon(async () => copy.notices.at(-1)?.spaceRev === copy.rev)
    is('the last notice', chain(copy).at(-1)?.spaceRev, copy.rev)
    is('Bob is told of', tellsOf(copy, undefined, bob))
  })

  scene(at('changes, blobs, and page by page'), async () => {
    const { alice, bob, carol, copy, space } = world
    copy.kinds = []
    const collection = NOTE
    for (const one of [alice, bob]) {
      const bytes = Buffer.from(`a file of ${one.name}`)
      const { blob } = await one.post('com.atproto.repo.uploadBlob', new Uint8Array(bytes), { kind: 'text/plain' })
      const writes = [
        { $type: `${S}applyWrites#create`, collection, rkey: 'with', value: { $type: NOTE, text: 'with a file', file: blob } },
        { $type: `${S}applyWrites#update`, collection, rkey: 'n1', value: { $type: NOTE, text: 'changed' } },
        { $type: `${S}applyWrites#delete`, collection, rkey: 'n2' },
      ]
      await one.post(`${S}applyWrites`, { space, repo: one.did, writes })
      await one.write(space, 'n1', 'changed once more')
      const { cids } = (await copy.reader.listBlobs({ repo: one.did })).body
      is(`the blobs of ${one.name}`, cids, [blob.ref.$link])
      const got = await copy.reader.getBlob({ repo: one.did, cid: cids[0] })
      is(`the blob of ${one.name}`, Buffer.from(got.body ?? got).toString(), bytes.toString())
      const { body } = await copy.reader.getRecord(NOTE, 'n1', { repo: one.did })
      is(`a record of ${one.name} with its MAC`, body.value.text, 'changed once more')
    }
    await agree('after changes', copy, [alice, bob, carol])
    is('all of that came as operations', copy.kinds, ['changes', 'changes'])
    // From the beginning, one operation at a time
    for (const one of [alice, bob]) {
      const ops = []
      let cursor
      do {
        const { body } = await copy.reader.listRepoOps({ repo: one.did, limit: 1, cursor })
        ops.push(...body.ops)
        cursor = body.cursor
      } while (cursor)
      const left = new Map()
      for (const op of ops) op.cid ? left.set(`${op.collection}/${op.rkey}`, op.cid.toString()) : left.delete(`${op.collection}/${op.rkey}`)
      is(`the operations of ${one.name}`, Object.fromEntries([...left].sort()), Object.fromEntries(Object.entries(await one.records(space)).sort()))
    }
    // Without operations there is only the whole repository.
    copy.kinds = []
    await bob.post(`${S}clearRecords`, { space, repo: bob.did })
    await agree('after Bob has cleared his', copy, [alice, bob, carol])
    is('that takes a file', copy.kinds, ['snapshot'])
    await bob.write(space, 'n5', 'anew')
    await agree('after that', copy, [alice, bob, carol])
  })

  scene(at('a member who goes, and a credential that is revoked'), async () => {
    const { alice, bob, carol, copy, space } = world
    await soon(async () => copy.notices.at(-1)?.spaceRev === copy.rev)
    copy.notices = []
    const { rev } = copy
    await alice.post(`${M}removeMembers`, { space, dids: [bob.did] })
    // There is one of Alice too, as the list of members is a record.
    await soon(async () => copy.notices.some((one) => one.repo === alice.did))
    is('that Bob is off', tellsOf(copy, rev, bob, '#repoRemoved'))
    await copy.catchUp()
    is('the copy has nothing of Bob', copy.has(bob.did), {})
    // His own server lets him write, and the authority's doesn't take note.
    await bob.write(space, 'n6', 'to nobody')
    await wait(1500)
    await agree('without Bob', copy, [alice, carol])
    await alice.post(`${M}putMembers`, { space, members: [{ did: bob.did, read: true, write: true }] })
    await bob.write(space, 'n7', 'back')
    await agree('with Bob again', copy, [alice, bob, carol])

    const credential = await copy.reader.authorize()
    const { jti } = JSON.parse(Buffer.from(credential.token.split('.')[1], 'base64url').toString())
    const read = async () => xrpc(bob.server, `${S}listRecords`, { query: { space, repo: bob.did }, headers: await credential.headers(bob.did) })
    is('the credential is good', (await read()).records.length, 3)
    const { token } = await alice.get(`${A}getServiceAuth`, { aud: bob.did, lxm: `${S}notifyCredentialsRevoked` })
    await xrpc(bob.server, `${S}notifyCredentialsRevoked`, { body: { space, credentials: [jti] }, headers: { authorization: `Bearer ${token}` } })
    is('and no longer', await refusal(read()), 'CredentialRevoked')
    // The library gets itself another one.
    await bob.write(space, 'n8', 'after that')
    await agree('with a new credential', copy, [alice, bob, carol])
    is('it is another one', (await copy.reader.authorize()).token !== credential.token)
  })

  scene(at('our server is killed while they write'), async () => {
    const { alice, bob, carol, copy, space } = world
    const told = new Map([alice, bob, carol].map((one) => [one, []]))
    let isOver = false
    const reading = (async () => {
      while (!isOver) {
        await copy.catchUp().catch(() => {})
        await wait(50)
      }
    })()
    const writing = [alice, bob, carol].map(async (one) => {
      for (let count = 0; count < 60; count++) {
        const rkey = `k${count}`
        const { cid } = await one.insist(() => one.write(space, rkey, `${count} in the middle`))
        told.get(one).push([`${NOTE}/${rkey}`, cid])
        await wait(20)
      }
    })
    for (let count = 0; count < 3; count++) {
      await wait(400)
      await ask('kill', 'ours')
      await wait(200)
      await ask('start', 'ours')
    }
    await Promise.all(writing)
    isOver = true
    await reading
    for (const [one, all] of told) {
      const has = await one.records(space)
      is(`nothing that ${one.name} was told is gone`, all.filter(([path, cid]) => has[path] !== cid), [])
    }
    // Whoever wasn't there is told again after a minute at the most.
    await agree('after three kills', copy, [alice, bob, carol], { seconds: 90 })
    // One write that nobody was there to hear of
    if (away === 'theirs') {
      await ask('kill', 'ours')
      await bob.write(space, 'alone', 'nobody hears it')
      await ask('start', 'ours')
    } else {
      await bob.write(space, 'alone', 'answered, and gone')
      await ask('kill', 'ours')
      await ask('start', 'ours')
      await agree('after one that was answered last', copy, [alice, bob, carol], { seconds: 90 })
      await ask('kill', 'theirs')
      await bob.write(space, 'alone', 'nobody hears it')
      await ask('start', 'theirs')
    }
    await agree('after one that was alone', copy, [alice, bob, carol], { seconds: 90 })
  })

  scene(at('the space moves, and comes back'), async () => {
    const { alice, bob, carol, copy, space } = world
    for (const to of [away, home]) {
      const from = alice.server
      const those = (server) => [bob, carol].filter((one) => one.server === server)
      const [[name, old]] = await move(alice, to)
      is(`what moves to ${names[to]}`, name, space)
      const meta = async (person) => metaOf((await person.get(`${S}exportSpaceMeta`, { space })).bytes)
      is(`the policy, the members and the writers at ${names[to]}`, await meta(alice), await metaOf(old))
      is(`${names[from]} gives no credentials any more`, await refusal(xrpc(from, `${S}authorizeSpaceSync`, { body: { space, credentialKey: (await copy.reader.authorize()).key.did() } })), 'RepoDeactivated')
      const { spaces } = await alice.get(`${S}listSpaces`, { spaceType: TYPE })
      is(`the rev of the space at ${names[to]}`, spaces.find((one) => one.space === space).spaceRev, copy.rev)
      // Our server still has the document from before.
      if (from === 'ours') for (const one of those(from)) await one.write(space, `left-for-${to}`, 'a moment after the move')
      // It finds the new server by the document, and its place in the list is the same as before.
      copy.notices = []
      await copy.reader.authorize({ renew: true })
      copy.kinds = []
      await copy.catchUp()
      is(`the copy goes on at ${names[to]}`, copy.kinds.filter((kind) => kind !== 'changes' && kind !== 'snapshot'), [])
      await agree(`at ${names[to]}`, copy, [alice, bob, carol], { moved: alice })
      const { rev } = copy
      const all = [alice, ...those(to), ...(from === 'ours' ? those(from) : [])]
      for (const one of all) await one.write(space, `at-${to}-${one.name}`, 'after the move')
      await agree(`writes at ${names[to]}`, copy, [alice, bob, carol])
      await soon(async () => copy.notices.at(-1)?.spaceRev === copy.rev)
      for (const one of all) is(`${names[to]} tells of ${one.name}`, tellsOf(copy, rev, one))
    }
  })

  scene(at('the space is deleted'), async () => {
    const { alice, bob, copy, space } = world
    copy.notices = []
    const before = await bob.records(space)
    await alice.post(`${S}deleteSpace`, { space })
    await soon(async () => copy.notices.length)
    is('the last notice', copy.notices.map((one) => one.$type), [`${S}notifySpaceUpdate#spaceDeleted`])
    is('there are no credentials', await refusal(copy.reader.authorize({ renew: true })), 'SpaceDeleted')
    is("Bob's own records stay", await bob.records(space), before)
    is("Alice's don't", await refusal(alice.commit(space)), 'RepoNotFound')
  })
}

let total = 0
let bad = 0
for (const [name, run] of scenes) {
  const began = Date.now()
  checks = 0
  wrong = []
  await run().catch((error) => wrong.push(`${error.stack ?? error}`))
  say({ scene: name, checks, wrong, seconds: (Date.now() - began) / 1000 })
  total += checks
  bad += wrong.length
}
say({ checks: total, wrong: bad })
process.exit(bad ? 1 : 0)
