// The reference's own client library (@atproto/oauth-client-node) asks a server of ours for a sign-in, as an app does, and a person answers on the
// page. For library.py.
//
//   node library.mjs MODULES PORT > what it saw, as JSON
//
// With SLOW=SECONDS it is only about files that take so long to come.
//
// MODULES is a folder node_modules with the built library, which is only read. All that the library sends goes to 127.0.0.1:PORT, whatever name
// it was for, and anything for another name than the server's fails, so nothing goes out.
import { readFile, writeFile } from 'node:fs/promises'
import { request } from 'node:http'
import { connect } from 'node:net'
import { FORUM, HERE, client, forgetful, hosted, loopback, network, naming, newKey, send, SETS, signing, spacing } from './app.mjs'

/** Asks twice for a sign-in. What it saw, and what the browser would be sent to, without what is new each time. */
const signIns = async (metadata, address, without) => {
  const net = network(address, without)
  const app = client(metadata, net)
  const told = []
  for (const state of ['first', 'second']) {
    try {
      const url = await app.authorize(HERE, { state })
      const request = url.searchParams.get('request_uri') ?? ''
      told.push([url.origin + url.pathname, url.searchParams.get('client_id'), request.startsWith('urn:ietf:params:oauth:request_uri:'), [...url.searchParams.keys()]])
    } catch (error) {
      told.push([error.constructor.name, error.error ?? null])
    }
  }
  return { seen: net.seen, told }
}

const plain = (text) => text.replaceAll('&quot;', '"').replaceAll('&#39;', "'").replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&')

/** What a browser does with the page: fills in its form, and presses a button. Gives where it is sent then. */
const answerPage = async (url, address, written, answer) => {
  const sent = await press(url, address, written, answer)
  if (sent.status !== 303) throw new Error(`the form: ${sent.status} ${await sent.text()}`)
  return new URL(sent.headers.get('location'))
}

const press = async (url, address, written, answer) => {
  const page = await send(address, url.pathname + url.search, { headers: { 'Sec-Fetch-Site': 'cross-site', 'Sec-Fetch-Mode': 'navigate', 'Sec-Fetch-Dest': 'document' } })
  const text = await page.text()
  if (page.status !== 200) throw new Error(`the page: ${page.status} ${text}`)
  const fields = new URLSearchParams()
  for (const [, attributes] of text.matchAll(/<input ([^>]*)>/g)) {
    const of = (name) => plain(attributes.match(new RegExp(`(?:^| )${name}="([^"]*)"`))?.[1] ?? '')
    fields.set(of('name'), written[of('name')] ?? of('value'))
  }
  if (!text.includes(`<button name="answer" value="${answer}"`)) throw new Error(`no button ${answer}: ${text}`)
  fields.set('answer', answer)
  const form = { 'Content-Type': 'application/x-www-form-urlencoded', Origin: HERE, 'Sec-Fetch-Site': 'same-origin', 'Sec-Fetch-Mode': 'navigate', 'Sec-Fetch-Dest': 'document' }
  return await send(address, text.match(/<form method="post" action="([^"]*)">/)[1], { method: 'POST', headers: form, body: fields })
}

/** Two people, and one of them twice, answer the same request at once. How often each status came, and how many codes there were. */
const race = async (address) => {
  const url = await client(hosted, network(address)).authorize(HERE, { state: 'raced' })
  const names = ['alice', 'bob', 'alice', 'bob']
  const all = await Promise.all(names.map((name) => press(url, address, { identifier: `${name}.pds.test`, password: PASSWORD }, 'allow')))
  const winners = new Set(names.filter((_, at) => all[at].status === 303))
  const codes = new Set(all.map((one) => one.headers.get('location')).filter(Boolean))
  return [winners.size, codes.size, all.map((one) => one.status).sort((a, b) => a - b).join(' ')]
}

/** An app with the session that it has kept. `goOn`: what comes of a refresh, and of nothing else if `refresh` is false. */
const keeper = (metadata, address, upload, nonces) => {
  const net = network(address, undefined, upload, nonces)
  const sessions = forgetful()
  const app = client(metadata, net, sessions)
  const goOn = async (sub, refresh = true) => {
    try {
      const session = await app.restore(sub, refresh)
      const { scope, aud, iss, expired } = await session.getTokenInfo(false)
      return [scope, aud, iss, expired]
    } catch (error) {
      return [error.constructor.name, error.message]
    }
  }
  const tokens = () => [...sessions.kept.values()].flatMap(({ tokenSet }) => [tokenSet.access_token, tokenSet.refresh_token])
  return { net, sessions, app, goOn, tokens }
}

const posts = (seen) => seen.filter(([method]) => method === 'POST').map(([, ...rest]) => rest)

/** A sign-in, and if it comes to that a refresh and the end. `change`: what happens to the answer on its way to the app. */
const through = async (metadata, address, answer, change = () => undefined) => {
  const { net, sessions, app, goOn, tokens } = keeper(metadata, address)
  const url = await app.authorize(HERE, { state: 'mine' })
  const back = await answerPage(url, address, { identifier: 'alice.pds.test', password: PASSWORD }, answer)
  const place = back.origin + back.pathname
  const names = [...back.searchParams.keys()]
  change(back.searchParams)
  const before = net.seen.length
  const secrets = [url.searchParams.get('request_uri'), back.searchParams.get('code')]
  let told
  try {
    const { session, state } = await app.callback(back.searchParams)
    const { sub } = session
    told = [sub === dids.alice ? 'a session of Alice' : sub, state, await goOn(sub, false)]
    secrets.push(...tokens())
    told.push(await goOn(sub))
    secrets.push(...tokens())
    const kept = sessions.kept.get(sub)
    await session.signOut()
    // An app that has forgotten to forget it.
    await sessions.set(sub, kept)
    told.push(await goOn(sub))
  } catch (error) {
    told = [error.constructor.name, error.message, error.state ?? null]
  }
  return { place, names, told, seen: posts(net.seen.slice(before)), secrets: [...secrets, ...net.signed], signed: net.signed.length, twice: net.signed.length - new Set(net.signed).size }
}

/** Somebody has a copy of all that the app keeps, its key too, and comes after the app has refreshed. What both hear then, and the app's next session. */
const stolen = async (address) => {
  const { net, sessions, app, goOn } = keeper(hosted, address)
  const signIn = async () => {
    const url = await app.authorize(HERE)
    return (await app.callback((await answerPage(url, address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)).session.sub
  }
  const sub = await signIn()
  const theirs = sessions.kept.get(sub)
  const told = [await goOn(sub)]
  const ours = sessions.kept.get(sub)
  for (const kept of [theirs, ours]) {
    await sessions.set(sub, kept)
    told.push(await goOn(sub))
  }
  await signIn()
  told.push(await goOn(sub))
  return { told, seen: posts(net.seen).filter(([path]) => path !== '/oauth/par') }
}

/** Three who ask in the name of an app that signs: one doesn't sign, the others do with a key of their own, one of them by the name of the app's. */
const pretend = async (address, { keyset, ...theirs }) => {
  const told = []
  for (const more of [{ token_endpoint_auth_method: 'none', token_endpoint_auth_signing_alg: undefined, jwks_uri: undefined }, { keyset: [await newKey('first')] }, { keyset: [await newKey('mine')] }]) {
    try {
      told.push((await client({ ...theirs, ...more }, network(address)).authorize(HERE)).href)
    } catch (error) {
      told.push([error.constructor.name, error.error, error.errorDescription])
    }
  }
  return told
}

/** An app has two keys, and uses the first for somebody new. It gets a third that its list doesn't have. What each key gets of a session that the first began. */
const otherKeys = async (address, theirs) => {
  const { net, sessions, app, goOn } = keeper(theirs, address)
  const { sub } = (await app.callback((await answerPage(await app.authorize(HERE), address, { identifier: 'bob.pds.test', password: PASSWORD }, 'allow')).searchParams)).session
  const kept = sessions.kept.get(sub)
  const before = net.seen.length
  const told = [kept.authMethod]
  for (const key of [2, 0, 1, 0]) {
    const all = [...theirs.keyset, await newKey('third')]
    const other = keeper({ ...theirs, keyset: [all[key]] }, address)
    await other.sessions.set(sub, { ...sessions.kept.get(sub), authMethod: { method: 'private_key_jwt', kid: all[key].kid } })
    told.push(await other.goOn(sub))
    net.seen.push(...other.net.seen)
    if (other.sessions.kept.has(sub)) await sessions.set(sub, other.sessions.kept.get(sub))
  }
  return { told, seen: posts(net.seen.slice(before)) }
}

/** Writes a lexicon into Frank's repository, where our server finds it as it finds anybody's: by name, by DID, and then by asking who has it. */
const publish = async (token, id, main) => {
  const record = { $type: 'com.atproto.lexicon.schema', lexicon: 1, id, defs: { main } }
  await call('repo.putRecord', { repo: dids.frank, collection: record.$type, rkey: id, record }, { Authorization: `Bearer ${token}` })
}

const publishSet = async (token, collection) => {
  const permissions = [
    { type: 'permission', resource: 'repo', collection: [collection], action: ['create'] },
    { type: 'permission', resource: 'rpc', lxm: ['com.example.getThing'], aud: '*' },
    // Not under the set's own domain, so it doesn't count.
    { type: 'permission', resource: 'repo', collection: ['org.example.note'] },
  ]
  await publish(token, SETS[0], { type: 'permission-set', title: 'Notes', permissions })
}

/** What the page has for an app, line by line. */
const listOf = async (url, address) => {
  const page = await (await send(address, url.pathname + url.search, { headers: { 'Sec-Fetch-Mode': 'navigate', 'Sec-Fetch-Dest': 'document' } })).text()
  return [...page.matchAll(/<li[^>]*>(.*?)<\/li>/g)].map(([, text]) => plain(text.replaceAll(/<.*?>/g, '')))
}

/** An app asks for a set by its name. What the page says of it, what the app gets and may do, what a change of the set does to that, and what comes of a set that nobody has. */
const byName = async (address) => {
  const { accessJwt } = JSON.parse(await call('server.createSession', { identifier: dids.frank, password: PASSWORD }))
  await publishSet(accessJwt, 'com.example.note')
  const { app, goOn } = keeper(naming, address)
  const [set, none] = SETS.map((id) => `atproto include:${id}`)
  const url = await app.authorize(HERE, { scope: set })
  const listed = await listOf(url, address)
  const { session } = await app.callback((await answerPage(url, address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)
  const told = []
  const write = async (collection) => {
    const body = JSON.stringify({ repo: session.sub, collection, record: { $type: collection, text: 'by an app' } })
    const answer = await session.fetchHandler('/xrpc/com.atproto.repo.createRecord', { method: 'POST', body, headers: { 'Content-Type': 'application/json' } })
    told.push(answer.ok ? answer.status : [answer.status, (await answer.json()).message])
  }
  await write('com.example.note')
  await write('org.example.note')
  const ticket = await session.fetchHandler('/xrpc/com.atproto.server.getServiceAuth?aud=did:web:api.example.com%23thing&lxm=com.example.getThing')
  told.push(ticket.ok ? ticket.status : [ticket.status, (await ticket.json()).message])
  // We don't ask for it again on the same day, so the app goes on with what it had.
  await publishSet(accessJwt, 'com.example.letter')
  told.push(await goOn(session.sub))
  await write('com.example.letter')
  try {
    await app.authorize(HERE, { scope: none })
    told.push('a set that nobody has')
  } catch (error) {
    told.push([error.constructor.name, error.error, error.errorDescription])
  }
  return { listed, told }
}

/** An app gets into spaces of one type: what the page says of it, what it gets, and what it may do in the space that it makes and elsewhere. */
const inSpaces = async (address) => {
  const { accessJwt } = JSON.parse(await call('server.createSession', { identifier: dids.frank, password: PASSWORD }))
  await publish(accessJwt, FORUM, { type: 'space', key: 'any', title: 'Forums', collections: ['com.example.note'] })
  const { app, goOn } = keeper(spacing, address)
  const url = await app.authorize(HERE, { scope: spacing.scope })
  const listed = await listOf(url, address)
  const { session } = await app.callback((await answerPage(url, address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)
  const told = []
  const ask = async (path, body) => {
    const answer = await session.fetchHandler(`/xrpc/com.atproto.${path}`, body && { method: 'POST', body: JSON.stringify(body), headers: { 'Content-Type': 'application/json' } })
    const got = await answer.json()
    told.push(answer.ok ? [path.split('?')[0], answer.status] : [path.split('?')[0], answer.status, got.message.replaceAll(session.sub, 'DID')])
    return got
  }
  const { space } = await ask('space.createSpace', { spaceType: FORUM, skey: 'main', policy: { $type: 'com.atproto.memberspace.policy' } })
  const write = (method, collection, more = {}) => ask(method, { repo: session.sub, collection, record: { $type: collection, text: 'by an app' }, ...more })
  await write('space.createRecord', 'com.example.note', { space })
  await write('space.createRecord', 'com.example.letter', { space })
  await write('repo.createRecord', 'com.example.note')
  const { records } = await ask(`space.listRecords?space=${space}&repo=${session.sub}`)
  await ask(`space.getDelegationToken?space=${space}`)
  await ask('space.deleteSpace', { space })
  await ask('space.listSpaces')
  const went = await goOn(session.sub)
  return { listed, told, records: records.length, session: [went[0].replaceAll(session.sub, 'DID'), ...went.slice(1)] }
}

/** What the library gets at methods with the token, and what went over the network for it. */
const uses = async (address) => {
  const { sessions, app } = keeper(hosted, address)
  const { sub } = (await app.callback((await answerPage(await app.authorize(HERE), address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)).session
  // The same app after a start, which has no nonce any more.
  const net = network(address)
  const again = client(hosted, net, sessions)
  const session = await again.restore(sub, false)
  const told = []
  const ask = async (path, body, type = 'application/json') => {
    const answer = await session.fetchHandler(`/xrpc/${path}`, body === undefined ? {} : { method: 'POST', body, headers: { 'Content-Type': type } })
    const got = await answer.json()
    told.push([path.split('?')[0].split('.').at(-1), answer.status, answer.ok ? Object.keys(got).join(' ') : got.message])
  }
  const whose = 'com.atproto.server.getSession'
  await ask(whose)
  await ask('com.atproto.repo.createRecord', JSON.stringify({ repo: sub, collection: 'com.example.note', record: { text: 'by an app' } }))
  await ask('com.atproto.repo.uploadBlob', 'a text', 'text/plain')
  await ask('com.atproto.server.getServiceAuth?aud=did:web:api.example.com&lxm=com.example.thing')
  await ask('com.atproto.server.getServiceAuth?aud=did:web:api.example.com')
  await ask('com.atproto.server.listAppPasswords')
  await ask('com.atproto.identity.updateHandle', JSON.stringify({ handle: 'other.pds.test' }))
  // The token from before a refresh: the library has to see that it is no good, get another one, and ask again.
  const old = sessions.kept.get(sub).tokenSet.access_token
  await again.restore(sub, true)
  const kept = sessions.kept.get(sub)
  await sessions.set(sub, { ...kept, tokenSet: { ...kept.tokenSet, access_token: old } })
  await ask(whose)
  const asked = net.seen.filter(([, path]) => !path.startsWith('/.well-known/'))
  return { told, seen: asked.map(([, path, status, error]) => [path.split('.').at(-1), status, error]) }
}

/** An app gives a service a token for an upload here, and is signed out. What the service hears before and after, though its token is good for 50 minutes. */
const lent = async (address) => {
  const { app } = keeper(hosted, address)
  const { session } = await app.callback((await answerPage(await app.authorize(HERE), address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)
  const upload = 'com.atproto.repo.uploadBlob'
  const made = await session.fetchHandler(`/xrpc/com.atproto.server.getServiceAuth?aud=did:web:pds.test&lxm=${upload}&exp=${Math.floor(Date.now() / 1000) + 3000}`)
  const { token } = await made.json()
  const told = []
  const ask = async (text) => {
    const answer = await send('10.7.0.22', `/xrpc/${upload}`, { method: 'POST', body: text, headers: { 'Content-Type': 'text/plain', Authorization: `Bearer ${token}` } })
    told.push([answer.status, answer.ok ? '' : (await answer.json()).message])
  }
  await ask('a text for the person')
  await session.signOut()
  await ask('another text')
  return { told, secrets: [token] }
}

/** Sends a file in so many seconds. In the middle of it, `halfway` gets the request's headers. */
const slowly = (seconds, hasLength, halfway) => (url, { headers, body }) =>
  new Promise((resolve, reject) => {
    const bytes = Buffer.from(body)
    let isAnswered = false
    const length = hasLength ? { 'content-length': bytes.length } : { 'transfer-encoding': 'chunked' }
    const out = request(url, { method: 'POST', headers: { ...Object.fromEntries(headers), ...length } }, async (answer) => {
      isAnswered = true
      const parts = []
      for await (const part of answer) parts.push(part)
      resolve(new Response(Buffer.concat(parts), { status: answer.statusCode, headers: answer.headers }))
    })
    out.on('error', reject)
    const send = async () => {
      const pieces = seconds * 2
      for (let at = 0; at < pieces && !isAnswered; at++) {
        await new Promise((resolve) => setTimeout(resolve, 500))
        if (at === seconds) await halfway(url, headers)
        out.write(bytes.subarray(Math.floor((at * bytes.length) / pieces), Math.floor(((at + 1) * bytes.length) / pieces)))
      }
      out.end()
    }
    send().catch(reject)
  })

/** The same by a client that looks for the answer only when it has sent everything, and gives up if it can't. */
const deafly = (seconds) => (url, { headers, body }) =>
  new Promise((resolve, reject) => {
    const bytes = Buffer.from(body)
    const { port, pathname } = new URL(url)
    const socket = connect(port, '127.0.0.1')
    socket.on('error', reject)
    const send = async () => {
      const fields = [...headers, ['Host', '127.0.0.1'], ['Content-Length', bytes.length]].map(([name, value]) => `${name}: ${value}\r\n`)
      socket.write(`POST ${pathname} HTTP/1.1\r\n${fields.join('')}\r\n`)
      const pieces = seconds * 2
      for (let at = 0; at < pieces && !socket.destroyed; at++) {
        await new Promise((resolve) => setTimeout(resolve, 500))
        socket.write(bytes.subarray(Math.floor((at * bytes.length) / pieces), Math.floor(((at + 1) * bytes.length) / pieces)))
      }
      let answer = ''
      for await (const part of socket) {
        answer += part
        const [head, text] = answer.split('\r\n\r\n')
        if (text === undefined || text.length < Number(head.match(/^content-length: (\d+)/im)[1])) continue
        const lines = head.split('\r\n').slice(1).map((line) => [line.slice(0, line.indexOf(':')), line.slice(line.indexOf(':') + 2)])
        return resolve(new Response(text, { status: Number(head.split(' ')[1]), headers: lines }))
      }
      reject(new Error(`no answer, but ${JSON.stringify(answer)}`))
    }
    send().catch(reject)
  })

/** An app that has no nonce any more, as after a minute's pause, sends a file so. It hears that only at the end of the first time, and has to get through with the second. */
const deaf = async (address, seconds) => {
  const nonces = forgetful()
  const { net, app } = keeper(hosted, address, deafly(seconds), nonces)
  const { session } = await app.callback((await answerPage(await app.authorize(HERE), address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams)
  nonces.kept.clear()
  return { ...(await sendFile(address, session, net)), least: 2 * seconds }
}

/** An app sends a file over a slow line, and something happens while it comes. What it hears, after how many seconds, and what went over the network. */
const slow = async (address, seconds, hasLength, meanwhile) => {
  let session
  const told = []
  const { net, app } = keeper(hosted, address, slowly(seconds, hasLength, async (url, headers) => told.push(await meanwhile(session, url, headers))))
  ;({ session } = await app.callback((await answerPage(await app.authorize(HERE), address, { identifier: 'alice.pds.test', password: PASSWORD }, 'allow')).searchParams))
  // It has a nonce now, so the upload isn't refused for want of one.
  await session.fetchHandler('/xrpc/com.atproto.server.getSession')
  const { told: last, ...rest } = await sendFile(address, session, net)
  return { told: [...told, ...last], ...rest, least: seconds }
}

const sendFile = async (address, session, net) => {
  const told = []
  const before = net.seen.length
  const start = Date.now()
  try {
    const answer = await session.fetchHandler('/xrpc/com.atproto.repo.uploadBlob', { method: 'POST', body: `${address} `.repeat(150_000), headers: { 'Content-Type': 'text/plain' } })
    told.push([answer.status, answer.ok ? '' : (await answer.json()).message])
  } catch (error) {
    told.push([error.constructor.name, error.message])
  }
  return { told, took: (Date.now() - start) / 1000, seen: posts(net.seen.slice(before)) }
}

const slowScenes = (seconds) =>
  Promise.all([
    slow('10.7.2.1', seconds, true, () => 'nothing'),
    slow('10.7.2.2', seconds, false, () => 'nothing'),
    slow('10.7.2.3', seconds, true, async (session) => (await session.getTokenInfo(true)).expired),
    slow('10.7.2.4', seconds, true, (session) => session.signOut()),
    // Somebody has seen the request, and sends another file with its token and its proof.
    slow('10.7.2.5', seconds, true, async (_session, url, headers) => (await (await fetch(url, { method: 'POST', headers, body: 'another file' })).json()).message),
    // Longer than http waits for a body that nobody wants, and twice.
    deaf('10.7.2.6', Math.min(seconds, 60)),
  ])

/** What becomes of an app's session when its account ends all of them. The library asks a method, and then for new tokens. */
const ended = async (address, name, end) => {
  const { net, app } = keeper(hosted, address)
  const written = { identifier: `${name}.pds.test`, password: PASSWORD }
  const { session } = await app.callback((await answerPage(await app.authorize(HERE), address, written, 'allow')).searchParams)
  const ask = async () => (await session.fetchHandler('/xrpc/com.atproto.server.getSession')).status
  const told = [await ask()]
  await end(name, dids[name])
  const before = net.seen.length
  told.push(await ask())
  const seen = net.seen.slice(before).filter(([, path]) => !path.startsWith('/.well-known/'))
  return { told, seen: seen.map(([, path, status, error]) => [path.split('.').at(-1), status, error]) }
}

/** Asks one of our methods for something that has to go well. */
const call = async (method, body, headers = {}) => {
  const sent = body ? { body: JSON.stringify(body), headers: { 'Content-Type': 'application/json', ...headers } } : { headers }
  const answer = await send('10.7.0.9', `/xrpc/com.atproto.${method}`, { method: 'POST', ...sent })
  if (answer.status !== 200) throw new Error(`${method}: ${answer.status} ${await answer.text()}`)
  return await answer.text()
}

/** The code in the only mail to somebody. library.py keeps them in a file. The answer to who asked for it may come before the mail does. */
const mailed = async (name) => {
  for (let tries = 0; tries < 200; tries++) {
    const code = JSON.parse(await readFile(process.env.MAILS, 'utf8').catch(() => '{}'))[`${name}@mail.test`]
    if (code) return code
    await new Promise((resolve) => setTimeout(resolve, 50))
  }
  throw new Error(`no mail for ${name}`)
}

const byMail = async (name) => {
  await call('server.requestPasswordReset', { email: `${name}@mail.test` })
  await call('server.resetPassword', { token: await mailed(name), password: 'another password' })
}

const byTakedown = (name, did) =>
  call('admin.updateSubjectStatus', { subject: { $type: 'com.atproto.admin.defs#repoRef', did }, takedown: { applied: true, ref: 'case' } }, { Authorization: process.env.ADMIN })

const byDeletion = async (name, did) => {
  const { accessJwt } = JSON.parse(await call('server.createSession', { identifier: did, password: PASSWORD }))
  await call('server.requestAccountDelete', undefined, { Authorization: `Bearer ${accessJwt}` })
  await call('server.deleteAccount', { did, password: PASSWORD, token: await mailed(name) })
}

const PASSWORD = 'a password of the test'
const keyset = [await newKey('first'), await newKey('second')]
const [beside, within] = [await signing('signs', keyset, true), await signing('signs-too', keyset, false)]
await writeFile(process.env.PAPERS, JSON.stringify({ ...beside.papers, ...within.papers, [naming.client_id]: client(naming, network('')).clientMetadata, [spacing.client_id]: client(spacing, network('')).clientMetadata }))
const dids = {}
for (const name of ['alice', 'bob', 'carol', 'dave', 'erin', 'frank']) {
  const made = await send('10.7.0.9', '/xrpc/com.atproto.server.createAccount', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ handle: `${name}.pds.test`, email: `${name}@mail.test`, password: PASSWORD }),
  })
  if (made.status !== 200) throw new Error(`createAccount: ${made.status} ${await made.text()}`)
  dids[name] = (await made.json()).did
}

if (process.env.SLOW) {
  console.log(JSON.stringify(await slowScenes(Number(process.env.SLOW))))
  process.exit(0)
}

console.log(
  JSON.stringify({
    metadata: client(hosted, network('')).clientMetadata,
    loopback: await signIns(loopback, '10.7.0.1'),
    hosted: await signIns(hosted, '10.7.0.2'),
    // Without the nonce in the answer the library can't get through. If it does, this test sees nothing.
    planted: await signIns(loopback, '10.7.0.3', 'DPoP-Nonce'),
    password: PASSWORD,
    allowed: await through(hosted, '10.7.0.4', 'allow'),
    allowedHere: await through(loopback, '10.7.0.5', 'allow'),
    denied: await through(hosted, '10.7.0.6', 'deny'),
    // Another server's name in the answer, or none: the library has to refuse it, or it doesn't look at ours either.
    mixedUp: await through(hosted, '10.7.0.7', 'allow', (answer) => answer.set('iss', 'https://evil.example.com')),
    raced: [await race('10.7.1.1'), await race('10.7.1.2'), await race('10.7.1.3'), await race('10.7.1.4'), await race('10.7.1.5')],
    signed: await through(beside.app, '10.7.0.15', 'allow'),
    signedToo: await through(within.app, '10.7.0.16', 'allow'),
    pretended: await pretend('10.7.0.17', beside.app),
    otherKeys: await otherKeys('10.7.0.18', beside.app),
    byName: await byName('10.7.0.19'),
    inSpaces: await inSpaces('10.7.0.22'),
    nameless: await through(hosted, '10.7.0.8', 'allow', (answer) => answer.delete('iss')),
    stolen: await stolen('10.7.0.10'),
    uses: await uses('10.7.0.11'),
    lent: await lent('10.7.0.21'),
    ended: [await ended('10.7.0.12', 'carol', byMail), await ended('10.7.0.13', 'dave', byTakedown), await ended('10.7.0.14', 'erin', byDeletion)],
  }),
)
