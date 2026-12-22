// The way out of diamondback in the tests' network, in the place of conformance/egress. The server only talks to https and to names, and all that is in the tests' network is
// http://localhost:PORT, which here is https://portPORT.DOMAIN. Whatever says one of these addresses to the server says it so, and the tests' own clients find it by it too.
import { once } from 'node:events'
import { createServer, request } from 'node:http'
import { setTimeout as wait } from 'node:timers/promises'

export const DOMAIN = 'network.dev'
const AT = /https:\/\/port(\d+)\.network\.dev/g
export const nameOf = (port) => `port${port}.${DOMAIN}`
export const outside = (text) => text.replace(/http:\/\/localhost:(\d+)/g, (_, port) => `https://${nameOf(port)}`)
const local = (text) => text.replace(AT, (_, port) => `http://localhost:${port}`)

/** The passwords that the tests' clients have sent, by the port of the server and the DID. For the tests that look inside for what an account could ask for itself. */
const passwords = new Map()
export const passwordOf = (port, did) => passwords.get(`${port} ${did}`)

/** What the tests' clients say to a server of ours goes past here, and who sees to that, by the server's port. */
export const servers = new Map()
const WRITES = new Set(['createRecord', 'putRecord', 'deleteRecord', 'applyWrites', 'clearRecords'].map((name) => `com.atproto.space.${name}`))

const plainFetch = globalThis.fetch
globalThis.fetch = async (input, init) => {
  const [, port, method] = /^http:\/\/localhost:(\d+)\/xrpc\/([^?]+)/.exec(input.url ?? `${input}`) ?? []
  const server = servers.get(Number(port))
  if (!server) return goTo(input, init)
  // The tests have their apps come with a token that isn't one.
  const authorization = new Headers(init?.headers ?? input.headers).get('authorization')
  const go = authorization?.startsWith('DPoP ') ? server.asApp : goTo
  const isSignIn = /^com\.atproto\.server\.create(?:Account|Session)$/.test(method)
  if (!isSignIn && !WRITES.has(method)) return go(input, init)
  const sent = await new Request(input instanceof Request ? input.clone() : input, input instanceof Request ? init : { duplex: 'half', ...init }).clone().text().catch(() => '')
  const before = server.wayOut.updates
  const answer = await go(input, init)
  if (!answer.ok || !sent) return answer
  if (!isSignIn) {
    const [, authority] = /^at:space\/([^/]+)/.exec(JSON.parse(sent).space)
    await server.wayOut.told(before, !passwordOf(port, authority))
    return answer
  }
  const { did } = await answer.clone().json()
  const { password } = JSON.parse(sent)
  // Not an app's, as those don't have the form of one that a test would choose.
  if (password && !/^[a-z2-7]{4}(-[a-z2-7]{4}){3}$/.test(password)) passwords.set(`${port} ${did}`, password)
  return answer
}

// The tests' clients follow what a DID's document says.
export function goTo(input, init) {
  if (typeof input === 'string') return plainFetch(local(input), init)
  if (input instanceof URL) return plainFetch(new URL(local(input.href)), init)
  return local(input.url) === input.url ? plainFetch(input, init) : plainFetch(new Request(local(input.url), input), init)
}

export class WayOut {
  constructor(world) {
    this.world = world
    /** The paths of the requests that are under way, when the last one began or ended, and how many times this server has told another one of a write in a space. */
    this.underWay = new Set()
    this.last = 0
    this.updates = 0
    this.server = createServer((asked, answer) => {
      const one = { path: new URL(asked.url).pathname }
      this.underWay.add(one)
      this.last = Date.now()
      answer.on('close', () => {
        this.underWay.delete(one)
        this.last = Date.now()
        if (one.path.endsWith('/com.atproto.space.notifyRepoUpdate')) this.updates++
      })
      this.pass(asked, answer).catch((error) => {
        if (answer.headersSent) answer.destroy()
        else this.fail(answer, error.failure ?? 'connect-failure')
      })
    })
  }

  async start() {
    await once(this.server.listen(0, '127.0.0.1'), 'listening')
    return this.server.address().port
  }

  async stop() {
    this.server.closeAllConnections()
    this.server.close()
  }

  /** Until nothing that is meant is under way, and nothing new has come for a moment. */
  async quiet(moment = 150, isMeant = () => true) {
    const from = Date.now()
    while ([...this.underWay].some(isMeant) || Date.now() - Math.max(from, this.last) < moment) await wait(10)
  }

  /** The reference answers a write in a space once the space's authority has heard of it, and we answer before. So this waits, as the tests go on from there. What syncers hear comes later there too.
   * `before`: `updates` from before the write. `isElsewhere`: the authority is at another server, so there has to be one more. */
  async told(before, isElsewhere, patience = 2000) {
    const until = Date.now() + patience
    while (isElsewhere && this.updates === before && Date.now() < until) await wait(10)
    await this.quiet(100, ({ path }) => !path.endsWith('/com.atproto.space.notifySpaceUpdate'))
  }

  fail(answer, why) {
    answer.writeHead(502, { 'egress-error': why, 'content-length': 0 }).end()
  }

  async pass(asked, answer) {
    const url = new URL(asked.url)
    const say = (status, body) => answer.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body))
    if (url.host === 'egress') {
      if (url.pathname === '/mail') {
        const parts = []
        for await (const part of asked) parts.push(part)
        // The server waits for the one that takes the mail, and that may be a test.
        await this.world.mail(JSON.parse(Buffer.concat(parts).toString()))
        return answer.writeHead(204).end()
      }
      const name = url.searchParams.get('name')
      const did = name.startsWith('_atproto.') ? await this.world.handle(name.slice('_atproto.'.length)) : name.startsWith('_lexicon.') ? this.world.lexiconAuthority() : undefined
      return did ? say(200, { records: [`did=${did}`] }) : this.fail(answer, 'no-such-name')
    }
    const port = /^port(\d+)\.network\.dev$/.exec(url.host)?.[1]
    const isDirectory = url.host === `plc.${DOMAIN}`
    if (!port && !isDirectory) return this.fail(answer, 'no-such-name')
    const target = isDirectory ? new URL(url.pathname + url.search, this.world.plcUrl) : new URL(`http://localhost:${port}${url.pathname}${url.search}`)
    if (isDirectory) await this.world.lookUp(decodeURIComponent(url.pathname.slice(1)))
    const headers = Object.fromEntries(Object.entries(asked.headers).filter(([name]) => !name.startsWith('egress-')))
    const passed = request(target, { method: asked.method, headers: { ...headers, host: target.host } })
    // Where the document of a DID leads to a service, it has to be an address that the server takes.
    const isDocument = asked.method === 'GET' && (isDirectory ? /^\/did[^/]*$/.test(url.pathname) : url.pathname === '/.well-known/did.json')
    asked.pipe(passed)
    asked.on('close', () => asked.complete || passed.destroy())
    answer.on('close', () => passed.destroy())
    const got = await new Promise((resolve, reject) => passed.on('response', resolve).on('error', reject))
    if (isDocument) {
      const parts = []
      for await (const part of got) parts.push(part)
      const text = Buffer.from(outside(Buffer.concat(parts).toString()))
      return answer.writeHead(got.statusCode, { 'content-type': got.headers['content-type'] ?? 'application/json', 'content-length': text.length }).end(text)
    }
    const { connection, 'keep-alive': _, ...rest } = got.headers
    answer.writeHead(got.statusCode, rest)
    got.on('error', () => answer.destroy())
    got.pipe(answer)
    const patience = Number(asked.headers['egress-timeout-ms'] ?? 10_000)
    const late = new AbortController()
    wait(patience, null, { signal: late.signal }).then(() => answer.destroy(), () => {})
    answer.on('close', () => late.abort())
  }
}
