// What the reference says to scopes, to apps and their metadata, and to what they push to /oauth/par. Writes apps.json.
//
//   node apps.mjs REFERENCE > apps.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. Its provider runs here with a store that forgets, and
// with a `fetch` that knows the documents below and nothing else, so nothing goes out.
import { createRequire } from 'node:module'
import { join } from 'node:path'

const oauth = join(process.argv[2], 'packages/oauth')
const provider = join(oauth, 'oauth-provider')
const { OAuthProvider, Keyset } = await import(join(provider, 'dist/oauth-provider.js'))
const { buildErrorPayload, buildErrorStatus } = await import(join(provider, 'dist/errors/error-parser.js'))
const { oauthAuthorizationRequestParSchema } = await import(createRequire(join(provider, 'package.json')).resolve('@atproto/oauth-types'))
const at = (name) => import(join(oauth, 'oauth-scopes/dist/scopes', name))
const { AccountPermission } = await at('account-permission.js')
const { BlobPermission } = await at('blob-permission.js')
const { IdentityPermission } = await at('identity-permission.js')
const { IncludeScope } = await at('include-scope.js')
const { RepoPermission } = await at('repo-permission.js')
const { RpcPermission } = await at('rpc-permission.js')

// ---- Scopes

const POST = 'app.bsky.feed.post'
const PLC = 'did:plc:' + 'a'.repeat(24)
const texts = [
  'atproto', 'atproto?', 'atproto:', 'ATPROTO', 'transition:email', 'transition:generic', 'transition:chat.bsky', 'transition:', 'transition:other', 'openid', '',
  // repo
  'repo', 'repo:', 'repo:*', 'repo?', 'repo:?', `repo:${POST}`, `repo:${POST}?`, `repo:${POST}?action=create`, `repo:${POST}?action=create&action=delete`,
  `repo:${POST}?action=create&action=create`, `repo:${POST}?action=read`, `repo:${POST}?action=`, `repo:${POST}?action`, `repo:${POST}?actions=create`,
  `repo:${POST}?collection=app.bsky.feed.like`, `repo?collection=${POST}`, `repo?collection=${POST}&collection=app.bsky.feed.like`,
  `repo?collection=${POST}&collection=${POST}`, 'repo?collection=*', `repo?collection=*&collection=${POST}`, 'repo?action=create', 'repo:post', 'repo:app.bsky.*',
  `repo:${POST},app.bsky.feed.like`, 'repo:app%2Ebsky.feed.post', 'repo:app%2ebsky.feed.post', 'repo:app%zzbsky', 'repo:%', 'repo:%2', 'repo:%ff', 'repo:*?action=update&&',
  'repo?collection=app+bsky', 'repo?collection=app%2Ebsky.feed.post', 'repo?collection=%', 'repo?&collection=*', 'repo?collection=*&', 'repo?=', 'repo?collection=*&=',
  'REPO:*', 'repo:*#x', 'repo::*', 'repo:*:*', 'repo:*?action=create?action=delete',
  // blob
  'blob', 'blob:*/*', 'blob:image/*', 'blob:image/png', 'blob:IMAGE/PNG', 'blob:image', 'blob:image/', 'blob:/png', 'blob:*', 'blob:*/png', 'blob:image/p*g', 'blob:image/png/x',
  'blob?accept=image/png&accept=video/*', 'blob?accept=image/png&accept=image/*', 'blob?accept=*/*&accept=image/png', 'blob:image/svg+xml', 'blob?accept=image/svg+xml',
  'blob?accept=image/svg%2Bxml', 'blob:image/*?accept=video/*', 'blob:image/%2A', 'blob:image%2Fpng', 'blob:image/%', 'blob:image/%zz', 'blob:image/png?x=y', 'blob:text/plain;charset=utf-8',
  // rpc
  'rpc', 'rpc:*', 'rpc:*?aud=*', `rpc:${POST}`, `rpc:${POST}?aud=*`, `rpc:${POST}?aud=did:web:api.bsky.app%23bsky_appview`, `rpc:${POST}?aud=did:web:api.bsky.app#bsky_appview`,
  `rpc:${POST}?aud=did:web:api.bsky.app`, 'rpc:*?aud=did:web:api.bsky.app%23bsky_appview', `rpc?lxm=${POST}&lxm=app.bsky.feed.like&aud=*`, `rpc?lxm=${POST}&lxm=*&aud=*`,
  `rpc?lxm=${POST}&aud=*&aud=*`, `rpc?aud=*`, `rpc?lxm=${POST}`, `rpc:${POST}?aud=${PLC}%23x`, `rpc:${POST}?aud=${PLC}%23`, `rpc:${POST}?aud=did:plc:short%23x`,
  `rpc:${POST}?aud=did:key:zabc%23x`, `rpc:${POST}?aud=did:web:a.zz:path%23x`, `rpc:${POST}?aud=did:web:a.zz%253A443%23x`, `rpc:${POST}?aud=did:web:a.zz%253A8443%23x`,
  `rpc:${POST}?aud=did:web:localhost%23x`, `rpc:${POST}?aud=did:web:localhost%253A3000%23x`, `rpc:${POST}?aud=did:web:A.zz%23x`, `rpc:${POST}?aud=did:web:%23x`,
  `rpc:${POST}?aud=did:web:a.zz%23x%20y`, `rpc:${POST}?aud=did:web:a.zz%23x%23y`, `rpc:${POST}?aud=did:web:a%23x`, `rpc:post?aud=*`, `rpc:${POST}?aud=*&x=y`, `rpc:${POST}?lxm=*&aud=*`,
  `rpc:${POST}?aud=did:web:a.zz%23${'~!$&'.replace('&', '%26')}`, `rpc:${POST}?aud=did:web:a..zz%23x`, `rpc:${POST}?aud=did:web:-a.zz%23x`,
  // account, identity
  'account', 'account:email', 'account:repo', 'account:status', 'account:*', 'account:other', 'account:email?action=read', 'account:email?action=manage',
  'account:email?action=read&action=manage', 'account:email?action=write', 'account?attr=email', 'account?attr=email&attr=repo', 'account:email?attr=email', 'account:email?x=y', 'account:',
  'identity', 'identity:*', 'identity:handle', 'identity:other', 'identity?attr=handle', 'identity?attr=*', 'identity:handle?attr=handle', 'identity:handle?action=manage', 'identity:',
  // include
  'include', 'include:app.bsky.authFull', 'include:app.bsky.authFull?aud=did:web:api.bsky.app%23bsky_appview', 'include:app.bsky.authFull?aud=*', 'include:*', 'include:x',
  'include?nsid=app.bsky.authFull', 'include:app.bsky.authFull?nsid=app.bsky.authFull', 'include:app.bsky.authFull?x=y', 'include:app.bsky.authFull?aud=did:web:api.bsky.app',
  'include:app.bsky.authFull?aud=did:web:a.zz%23x&aud=did:web:b.zz%23x',
]
const meaning = (text) => {
  if (['atproto', 'transition:email', 'transition:generic', 'transition:chat.bsky'].includes(text)) return [text]
  let it
  if ((it = RepoPermission.fromString(text))) return ['repo', it.collection, it.action]
  if ((it = BlobPermission.fromString(text))) return ['blob', it.accept]
  if ((it = RpcPermission.fromString(text))) return ['rpc', it.lxm, it.aud]
  if ((it = AccountPermission.fromString(text))) return ['account', it.attr, it.action.includes('manage')]
  if ((it = IdentityPermission.fromString(text))) return ['identity', it.attr]
  if ((it = IncludeScope.fromString(text))) return ['include', it.nsid, it.aud ?? null]
  return null
}
// What isn't an escape makes `decodeURIComponent` throw, and then the error's name stands here.
const scopes = texts.map((text) => {
  try { return [text, meaning(text)] } catch (error) { return [text, error.name] }
})

// ---- The provider

const documents = new Map()
// Without `findClient`, as in the reference's PDS: there are no clients that somebody has registered.
const forgets = new Proxy({}, { get: (_, name) => (name === 'then' || name === 'findClient' ? undefined : async () => null) })
const server = new OAuthProvider({
  issuer: 'https://pds.test',
  keyset: new Keyset([]),
  store: forgets,
  dpopSecret: Buffer.alloc(32, 1),
  clientMetadataCache: { get: () => undefined, set: () => {}, del: () => {} },
  safeFetch: async (request) => {
    const url = typeof request === 'string' ? request : request.url
    if (!documents.has(url)) throw new TypeError('fetch failed')
    const { status = 200, type = 'application/json', body } = documents.get(url)
    return new Response(body, { status, headers: type ? { 'content-type': type } : {} })
  },
})

/** As the reference's handler does it, from the parsed body on. */
const push = async (sent, jkt = 'the key') => {
  try {
    const credentials = { client_id: sent.client_id }
    const parsed = await oauthAuthorizationRequestParSchema.parseAsync(sent, { path: ['body'] }).catch((error) => {
      throw Object.assign(new TypeError('Invalid authorization request'), { cause: error })
    })
    let kept
    server.requestManager.store = { createRequest: async (id, data) => { kept = data.parameters } }
    await server.pushedAuthorizationRequest(credentials, parsed, { jkt, jti: 'x', htm: 'POST', htu: 'x' }, { ipAddress: '192.0.2.1' })
    return { status: 201, kept }
  } catch (error) {
    return { status: buildErrorStatus(error), ...buildErrorPayload(error) }
  }
}

const HASH = 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM'
const GOOD = { response_type: 'code', code_challenge: HASH, code_challenge_method: 'S256', scope: 'atproto', state: 'x' }

// ---- Names

const names = [
  'https://app.zz/client.json', 'https://app.zz/a/b.json', 'https://app.zz/client.json?x=y', 'https://app.zz/client.json#x', 'https://app.zz/', 'https://app.zz', 'https://app.zz/a/',
  'https://app.zz:8443/client.json', 'https://app.zz:443/client.json', 'https://app.zz:/client.json', 'https://APP.zz/client.json', 'HTTPS://app.zz/client.json', 'https://u@app.zz/client.json', 'https://u:p@app.zz/client.json',
  'https://app.zz/a/../client.json', 'https://app.zz/./client.json', 'https://app.zz/%2e%2e/client.json', 'https://app.zz/%2E/client.json', 'https://app.zz//client.json', 'https://app.zz/cli ent.json', 'https://app.zz/clien\u00e9.json',
  'https://app.zz\\client.json', 'https://app.zz/a\\b', 'https://127.0.0.1/client.json', 'https://[::1]/client.json', 'https://2130706433/client.json', 'https://0x7f.1/client.json', 'https://127.1/client.json',
  'https://192.168.1.1/client.json', 'https://169.254.169.254/latest', 'https://localhost/client.json', 'https://app/client.json', 'https://app.local/client.json', 'https://app.test/client.json', 'https://app.internal/client.json',
  'https://app.zz./client.json', 'https://-app.zz/client.json', 'https://app..zz/client.json', 'https://app_x.zz/client.json', 'https://b\u00fccher.zz/client.json', 'https://xn--bcher-kva.zz/client.json',
  'https://app.zz/client.json\n', ' https://app.zz/client.json', 'https://app.zz/%zz', 'https://app.zz/a%2Fb', 'https:/app.zz/client.json', 'https:app.zz/client.json', 'ftp://app.zz/client.json', 'app.zz', 'nope', 'did:web:app.zz',
  'http://app.zz/client.json', 'http://127.0.0.1/client.json',
  'http://localhost', 'http://localhost/', 'http://localhost?', 'http://localhost/?', 'http://localhost:80', 'http://localhost:3000', 'http://localhost/x', 'http://localhost#x', 'http://localhost/#x', 'http://localhost.zz/client.json',
  'http://localhostx', 'HTTP://localhost', 'http://LOCALHOST', 'http://localhost?scope=atproto', 'http://localhost?scope=atproto%20transition:generic', 'http://localhost?scope=atproto+transition:generic', 'http://localhost?scope=transition:generic',
  'http://localhost?scope=', 'http://localhost?scope=atproto&scope=atproto', 'http://localhost?scope=atproto%20%20x', 'http://localhost?scope=atproto%20atproto', 'http://localhost?x=y', 'http://localhost?redirect_uri=http://127.0.0.1/cb',
  'http://localhost?redirect_uri=http%3A%2F%2F127.0.0.1%3A3000%2Fcb&redirect_uri=http%3A%2F%2F%5B%3A%3A1%5D%2Fcb', 'http://localhost?redirect_uri=http://localhost/cb', 'http://localhost?redirect_uri=https://app.zz/cb',
  'http://localhost?redirect_uri=', 'http://localhost?redirect_uri=http://127.0.0.1/cb%23x', 'http://localhost?redirect_uri=http://u@127.0.0.1/cb', 'http://localhost?redirect_uri=zz.app:/cb', 'http://localhost?redirect_uri=http://127.0.0.2/cb',
]
const checked = []
for (const id of names) {
  documents.clear()
  documents.set(id, { body: JSON.stringify({ client_id: id, scope: 'atproto', redirect_uris: ['https://app.zz/cb'], token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true }) })
  try { documents.set(new URL(id).href, documents.get(id)) } catch {}
  const { status, error, error_description, kept } = await push({ client_id: id, ...GOOD, redirect_uri: id.startsWith('http://') ? undefined : 'https://app.zz/cb' })
  // One that has two places for its answers has to say which.
  checked.push([id, status === 201 || error_description === 'redirect_uri is required', error ?? null, error_description ?? kept.redirect_uri])
}

// ---- Documents

const ID = 'https://app.zz/client.json'
const BASE = { client_id: ID, scope: 'atproto transition:generic', redirect_uris: ['https://app.zz/cb'], token_endpoint_auth_method: 'none', dpop_bound_access_tokens: true, grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'] }
const NATIVE = { ...BASE, application_type: 'native' }
const without = (name) => ({ ...BASE, [name]: undefined })
const papers = [
  ['as it should be', BASE], ['a native one', NATIVE], ['another client_id', { ...BASE, client_id: 'https://app.zz/other.json' }], ['no client_id', without('client_id')],
  ['no scope', without('scope')], ['no atproto', { ...BASE, scope: 'transition:generic' }], ['a scope twice', { ...BASE, scope: 'atproto atproto' }], ['two spaces', { ...BASE, scope: 'atproto  x' }], ['an empty scope', { ...BASE, scope: '' }],
  ['scope is a list', { ...BASE, scope: ['atproto'] }], ['a scope with a quote', { ...BASE, scope: 'atproto a"b' }], ['a scope that nobody knows', { ...BASE, scope: 'atproto what:ever' }],
  ['no grant_types', without('grant_types')], ['no code among them', { ...BASE, grant_types: ['refresh_token'] }], ['a code alone', { ...BASE, grant_types: ['authorization_code'] }], ['implicit', { ...BASE, grant_types: ['authorization_code', 'implicit'] }],
  ['client_credentials', { ...BASE, grant_types: ['authorization_code', 'client_credentials'] }], ['grant_types is a text', { ...BASE, grant_types: 'authorization_code' }], ['no grant at all', { ...BASE, grant_types: [] }],
  ['no response_types', without('response_types')], ['another response type', { ...BASE, response_types: ['token'] }], ['two response types', { ...BASE, response_types: ['code', 'code id_token'] }],
  ['pairwise', { ...BASE, subject_type: 'pairwise' }], ['public', { ...BASE, subject_type: 'public' }], ['no dpop', without('dpop_bound_access_tokens')], ['dpop is false', { ...BASE, dpop_bound_access_tokens: false }], ['dpop is a text', { ...BASE, dpop_bound_access_tokens: 'true' }],
  ['no method', without('token_endpoint_auth_method')], ['a secret', { ...BASE, token_endpoint_auth_method: 'client_secret_basic' }], ['a key without keys', { ...BASE, token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256' }],
  ['a native one with a key', { ...NATIVE, token_endpoint_auth_method: 'private_key_jwt', token_endpoint_auth_signing_alg: 'ES256', jwks_uri: 'https://app.zz/jwks.json' }],
  ['another type of app', { ...BASE, application_type: 'desktop' }], ['web, said so', { ...BASE, application_type: 'web' }], ['no redirect_uris', without('redirect_uris')], ['none of them', { ...BASE, redirect_uris: [] }], ['one that is a number', { ...BASE, redirect_uris: [1] }],
  ['with names and links', { ...BASE, client_name: 'An app', client_uri: 'https://app.zz', logo_uri: 'https://app.zz/logo.png', tos_uri: 'https://app.zz/tos', policy_uri: 'https://app.zz/policy', contacts: ['a@app.zz'] }],
  ['with what nobody knows', { ...BASE, whatever: { a: 1 } }],
]
const read = []
for (const [name, document] of papers) {
  documents.clear()
  documents.set(ID, { body: JSON.stringify(document) })
  const { status, error, error_description } = await push({ client_id: ID, ...GOOD, redirect_uri: 'https://app.zz/cb' })
  read.push([name, JSON.parse(JSON.stringify(document)), status === 201, error ?? null, error_description ?? null])
}
for (const [name, answer] of [
  ['404', { status: 404, body: JSON.stringify(BASE) }], ['201', { status: 201, body: JSON.stringify(BASE) }], ['another type', { type: 'text/plain', body: JSON.stringify(BASE) }], ['no type', { type: null, body: new TextEncoder().encode(JSON.stringify(BASE)) }],
  ['a charset', { type: 'application/json; charset=utf-8', body: JSON.stringify(BASE) }], ['ld+json', { type: 'application/ld+json', body: JSON.stringify(BASE) }], ['no JSON', { body: '<html>' }], ['a list', { body: '[]' }],
]) {
  documents.clear()
  documents.set(ID, answer)
  const { status, error, error_description } = await push({ client_id: ID, ...GOOD, redirect_uri: 'https://app.zz/cb' })
  read.push([name, { status: answer.status ?? 200, type: answer.type === undefined ? 'application/json' : answer.type, body: typeof answer.body === 'string' ? answer.body : JSON.stringify(BASE) }, status === 201, error ?? null, error_description ?? null])
}

// ---- Where the answer goes: what is declared, and what is asked for

const places = [
  'https://app.zz/cb', 'https://app.zz/cb?x=y', 'https://app.zz/cb/', 'https://app.zz/CB', 'https://APP.zz/cb', 'https://app.zz:443/cb', 'https://app.zz:8443/cb', 'https://app.zz', 'https://app.zz/', 'https://app.zz/cb#x', 'https://app.zz/a/../cb',
  'https://other.zz/cb', 'https://sub.app.zz/cb', 'https://u@app.zz/cb', 'https://app.zz.evil.zz/cb', 'https://localhost/cb', 'https://127.0.0.1/cb', 'https://app/cb', 'https://app.local/cb', 'http://app.zz/cb', 'http://localhost/cb', 'http://localhost:3000/cb',
  'http://127.0.0.1/cb', 'http://127.0.0.1:3000/cb', 'http://127.0.0.1:80/cb', 'http://127.0.0.1:4000/cb', 'http://127.0.0.1/other', 'http://127.0.0.1/cb?x=y', 'http://127.0.0.1', 'http://127.0.0.1/', 'http://127.0.0.2/cb', 'http://127.1/cb', 'http://2130706433/cb', 'http://[::1]/cb',
  'http://[::1]:3000/cb', 'http://[0:0:0:0:0:0:0:1]/cb', 'http://127.0.0.1.evil.zz/cb', 'http://127.0.0.1@evil.zz/cb', 'http://u@127.0.0.1/cb', 'http://127.0.0.1:3000@evil.zz/cb', 'http://127.0.0.1:99999/cb', 'http://127.0.0.1:/cb', 'http://127.0.0.1\\@evil.zz/cb',
  'zz.app:/cb', 'zz.app:/', 'zz.app:cb', 'zz.app://cb', 'zz.app:///cb', 'zz.other:/cb', 'app.zz:/cb', 'ZZ.app:/cb', 'zz.app.sub:/cb', 'app:/cb', 'javascript:alert(1)', 'javascript:/x', 'data:text/html,x', 'zz.app:/cb?x=y', 'zz.app:/cb#x', '', 'nope', '/cb', '//app.zz/cb',
]
const declared = []
for (const [kind, base] of [['web', BASE], ['native', NATIVE]]) {
  for (const place of places) {
    documents.clear()
    documents.set(ID, { body: JSON.stringify({ ...base, redirect_uris: [place] }) })
    const { status } = await push({ client_id: ID, ...GOOD, redirect_uri: place })
    declared.push([kind, place, status === 201])
  }
}
const asked = []
for (const one of ['https://app.zz/cb', 'http://127.0.0.1/cb', 'http://127.0.0.1:3000/cb', 'http://127.0.0.1:80/cb', 'http://[::1]/cb', 'zz.app:/cb', 'http://127.0.0.1/']) {
  documents.clear()
  documents.set(ID, { body: JSON.stringify({ ...NATIVE, redirect_uris: [one] }) })
  asked.push([one, (await Promise.all(places.map(async (place) => [place, (await push({ client_id: ID, ...GOOD, redirect_uri: place })).status]))).filter(([, status]) => status === 201).map(([place]) => place)])
}

// ---- Requests

const LOCAL = 'http://localhost?scope=atproto%20transition:generic%20repo:*%20what:ever%20openid%20include:app.bsky.authFull&redirect_uri=http%3A%2F%2F127.0.0.1%2Fcb'
const TWO = 'http://localhost?scope=atproto&redirect_uri=http%3A%2F%2F127.0.0.1%2Fcb&redirect_uri=http%3A%2F%2F127.0.0.1%2Fother'
const but = (change) => ({ client_id: LOCAL, ...GOOD, redirect_uri: 'http://127.0.0.1:4000/cb', ...change })
const requests = [
  ['good', but({})], ['no response_type', but({ response_type: undefined })], ['token', but({ response_type: 'token' })], ['an empty response_type', but({ response_type: '' })], ['no scope', but({ scope: undefined })], ['an empty scope', but({ scope: '' })],
  ['no atproto', but({ scope: 'transition:generic' })], ['two scopes', but({ scope: 'atproto transition:generic' })], ['one twice', but({ scope: 'atproto repo:* atproto' })], ['one that nobody knows', but({ scope: 'atproto what:ever' })], ['openid', but({ scope: 'atproto openid' })],
  ['one that is not declared', but({ scope: 'atproto transition:email' })], ['two spaces', but({ scope: 'atproto  repo:*' })], ['no challenge', but({ code_challenge: undefined, code_challenge_method: undefined })], ['a method alone', but({ code_challenge: undefined })],
  ['no method', but({ code_challenge_method: undefined })], ['plain', but({ code_challenge_method: 'plain' })], ['another method', but({ code_challenge_method: 's256' })], ['a short challenge', but({ code_challenge: 'x' })], ['no state', but({ state: undefined })], ['an empty state', but({ state: '' })],
  ['a state of any kind', but({ state: '\u00e9 &=#"<\u{1f600}\n' })], ['no redirect_uri', but({ redirect_uri: undefined })], ['an empty redirect_uri', but({ redirect_uri: '' })], ['no redirect_uri of two', { ...but({ redirect_uri: undefined }), client_id: TWO }], ['another redirect_uri', but({ redirect_uri: 'http://127.0.0.1/other' })],
  ['query', but({ response_mode: 'query' })], ['fragment', but({ response_mode: 'fragment' })], ['form_post', but({ response_mode: 'form_post' })], ['another mode', but({ response_mode: 'nope' })],
  ['prompt none', but({ prompt: 'none' })], ['prompt login', but({ prompt: 'login' })], ['prompt consent', but({ prompt: 'consent' })], ['prompt select_account', but({ prompt: 'select_account' })], ['prompt create', but({ prompt: 'create' })], ['another prompt', but({ prompt: 'nope' })],
  ['a handle', but({ login_hint: 'alice.pds.test' })], ['a handle in capitals', but({ login_hint: 'Alice.PDS.test' })], ['a DID', but({ login_hint: PLC })], ['did:web', but({ login_hint: 'did:web:a.zz' })], ['did:key', but({ login_hint: 'did:key:zabc' })], ['an address', but({ login_hint: 'a@b.zz' })], ['nobody', but({ login_hint: 'nope' })], ['an empty hint', but({ login_hint: '' })],
  ['the same key', but({ dpop_jkt: 'the key' })], ['another key', but({ dpop_jkt: 'another key' })], ['a nonce', but({ nonce: 'x' })], ['claims', but({ claims: '{}' })], ['what nobody knows', but({ whatever: 'x' })], ['state is a number', but({ state: 1 })],
  ['authorization_details', but({ authorization_details: '[{"type":"x"}]' })], ['display', but({ display: 'touch' })], ['another display', but({ display: 'nope' })], ['ui_locales', but({ ui_locales: 'fr-CA en' })], ['another locale', but({ ui_locales: '???' })], ['max_age', but({ max_age: '0' })],
]
const pushed = []
for (const [name, sent] of requests) {
  const { status, error, error_description, kept } = await push(JSON.parse(JSON.stringify(sent)))
  pushed.push([name, sent, status, error ?? null, error_description ?? { redirect_uri: kept.redirect_uri, scope: kept.scope, login_hint: kept.login_hint ?? null }])
}

console.log(JSON.stringify({ scopes, names: checked, documents: read, places: declared, asked, requests: pushed }, null, 1))
