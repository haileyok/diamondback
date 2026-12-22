// An app that signs people in with the reference's own client library, for library.mjs and browser.mjs. Their first two arguments are a folder node_modules
// with the built library, which is only read, and the port of our server on 127.0.0.1.
import { join } from 'node:path'

const [modules, port] = process.argv.slice(2)
const { JoseKey, NodeOAuthClient } = await import(join(modules, '@atproto/oauth-client-node/dist/index.js'))
export const HERE = 'https://pds.test'
const DIRECTORY = 'https://plc.test'

export const forgetful = () => {
  const kept = new Map()
  return { kept, get: async (key) => kept.get(key), set: async (key, value) => void kept.set(key, value), del: async (key) => void kept.delete(key) }
}

/** The network as an app sees it, and what went over it, with what an app signed to show who it is. `without`: a header of the answers that gets lost on the way.
 * `upload`: how a file is sent, if not at once. `nonces`: where the app keeps them, if not in the library's own place, which forgets them after a minute. */
export const network = (address, without, upload = fetch, nonces) => {
  const seen = []
  const signed = []
  const ask = async (input, init) => {
    const request = new Request(input, init)
    const url = new URL(request.url)
    if (url.origin === DIRECTORY) return documentOf(decodeURIComponent(url.pathname.slice(1)))
    if (url.origin !== HERE) throw new Error(`nothing is at ${url.origin}`)
    const headers = new Headers(request.headers)
    headers.set('X-Forwarded-For', address)
    const body = request.method === 'POST' ? await request.text() : undefined
    signed.push(...new URLSearchParams(body).getAll('client_assertion'))
    const send = url.pathname.endsWith('.uploadBlob') ? upload : fetch
    const answer = await send(`http://127.0.0.1:${port}${url.pathname}${url.search}`, { method: request.method, headers, body, redirect: 'manual' })
    const text = await answer.text()
    const back = new Headers(answer.headers)
    if (without) back.delete(without)
    seen.push([request.method, url.pathname, answer.status, answer.ok ? '' : JSON.parse(text).error])
    return new Response(text, { status: answer.status, headers: back })
  }
  return { ask, seen, signed, nonces }
}

/** What the directory says of a DID, by our server's word: the app wants to see that the account is on this server. It says so still when the account is gone. */
const documents = new Map()
const documentOf = async (did) => {
  if (!documents.has(did)) {
    const answer = await send('10.7.0.9', `/xrpc/com.atproto.repo.describeRepo?repo=${did}`, {})
    if (answer.status !== 200) return Response.json({}, { status: 404 })
    documents.set(did, (await answer.json()).didDoc)
  }
  return Response.json(documents.get(did))
}

/** `keyset`: the app's own keys, if it signs. The first is the one that it uses for somebody new. */
export const client = ({ keyset, ...metadata }, { ask, nonces }, sessionStore = forgetful()) =>
  new NodeOAuthClient({
    keyset,
    clientMetadata: {
      grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'], token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true,
      scope: 'atproto transition:generic', ...metadata,
    },
    stateStore: forgetful(), sessionStore, dpopNonceCache: nonces, fetch: ask, requestLock: (_name, run) => run(), plcDirectoryUrl: DIRECTORY,
    handleResolver: { resolve: async () => null },
  })

export const send = (address, path, init) => fetch(`http://127.0.0.1:${port}${path}`, { ...init, redirect: 'manual', headers: { ...init.headers, 'X-Forwarded-For': address } })

const redirect = 'http://127.0.0.1:8080/callback'
export const loopback = { client_id: `http://localhost?redirect_uri=${encodeURIComponent(redirect)}&scope=${encodeURIComponent('atproto transition:generic')}`, redirect_uris: [redirect] }
const id = 'https://app.example.com/client.json'
export const hosted = { client_id: id, redirect_uris: ['https://app.example.com/callback'], client_name: 'An app' }

/** An app that signs, with its keys in its metadata or beside them. Who asks for either gets what `papers` holds, by URL. */
export const signing = async (name, keyset, isBeside) => {
  const [at, keys] = [`https://app.example.com/${name}.json`, `https://app.example.com/${name}-keys.json`]
  const theirs = { ...hosted, client_id: at, token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', keyset }
  if (isBeside) theirs.jwks_uri = keys
  const app = client(theirs, network(''))
  const papers = { [at]: app.clientMetadata, ...(isBeside ? { [keys]: app.jwks } : {}) }
  return { app: theirs, papers }
}

/** An app that asks for sets of permissions by their names, and what it has at its URL. */
export const SETS = ['com.example.authFull', 'com.example.authNone']
export const naming = { ...hosted, client_id: 'https://app.example.com/names-sets.json', scope: ['atproto', ...SETS.map((id) => `include:${id}`)].join(' ') }
/** One that asks for what is in spaces of one type, and may make such a space. Which records it may write there is for the type to say. */
export const FORUM = 'com.example.forum'
export const spacing = { ...hosted, client_id: 'https://app.example.com/spaces.json', scope: `atproto space:${FORUM}?manage=create` }
export const newKey = (name) => JoseKey.generate(['ES256'], name)
