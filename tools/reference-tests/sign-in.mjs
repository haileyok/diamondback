// A real sign-in of an app, for the tests that only tell the reference's verifier whom an app acts for and what it may do. It is the reference's own client library, as a program on
// somebody's own computer, and a person who fills in our page and allows it.
import { pathToFileURL } from 'node:url'
import { resolve } from 'node:path'

const { NodeOAuthClient } = await import(pathToFileURL(resolve(process.env.REFERENCE_TESTS, 'packages/oauth/oauth-client-node/dist/index.js')).href)
const REDIRECT = 'http://127.0.0.1/callback'

const keeper = () => {
  const kept = new Map()
  return { get: async (key) => kept.get(key), set: async (key, value) => void kept.set(key, value), del: async (key) => void kept.delete(key) }
}

const plain = (text) => text.replaceAll('&quot;', '"').replaceAll('&#39;', "'").replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&amp;', '&')

/** What a browser does with the page: fills in its form and presses "allow". Gives what the app is sent back with. */
async function allow(url, written, ask) {
  const page = await ask(url, { headers: { 'sec-fetch-site': 'cross-site', 'sec-fetch-mode': 'navigate', 'sec-fetch-dest': 'document' } })
  const text = await page.text()
  if (page.status !== 200) throw new Error(`the page of a sign-in: ${page.status} ${text}`)
  const fields = new URLSearchParams({ answer: 'allow' })
  for (const [, attributes] of text.matchAll(/<input ([^>]*)>/g)) {
    const of = (name) => plain(new RegExp(`(?:^| )${name}="([^"]*)"`).exec(attributes)?.[1] ?? '')
    fields.set(of('name'), written[of('name')] ?? of('value'))
  }
  const [, action] = /<form method="post" action="([^"]*)">/.exec(text) ?? []
  const headers = { 'content-type': 'application/x-www-form-urlencoded', origin: url.origin, 'sec-fetch-site': 'same-origin', 'sec-fetch-mode': 'navigate', 'sec-fetch-dest': 'document' }
  const sent = await ask(new URL(plain(action), url), { method: 'POST', headers, body: fields.toString(), redirect: 'manual' })
  if (sent.status !== 303) throw new Error(`the form of a sign-in: ${sent.status} ${await sent.text()}`)
  return new URL(sent.headers.get('location')).searchParams
}

/** The session of an app that `did` has allowed `scope` at the server `issuer`. `ask`: a fetch that finds the server by its name. */
export async function signIn({ issuer, did, password, scope, ask }) {
  // The account may be on its way here, and its document still name the server that it comes from. An app only signs in where the document leads, so here it leads here.
  const document = { id: did, service: [{ id: '#atproto_pds', type: 'AtprotoPersonalDataServer', serviceEndpoint: issuer }] }
  const app = new NodeOAuthClient({
    clientMetadata: {
      client_id: `http://localhost?${new URLSearchParams({ redirect_uri: REDIRECT, scope })}`, redirect_uris: [REDIRECT], scope,
      grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'], token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true, application_type: 'native',
    },
    stateStore: keeper(), sessionStore: keeper(), requestLock: (_, run) => run(), handleResolver: { resolve: async () => null }, plcDirectoryUrl: 'https://directory.invalid',
    fetch: (input, init) => ((input.url ?? `${input}`).startsWith('https://directory.invalid/') ? Response.json(document) : ask(input, init)),
  }) // prettier-ignore
  const { session } = await app.callback(await allow(await app.authorize(issuer, { scope }), { identifier: did, password }, ask))
  return session
}
