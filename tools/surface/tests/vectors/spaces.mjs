// What the reference makes of permissions for spaces: which texts are one, what an app may do with it, what stands in its token, and how much its page warns. Writes spaces.json.
//
//   node spaces.mjs REFERENCE > spaces.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. Nothing here is random, and nothing goes out.
import { createRequire } from 'node:module'
import { join } from 'node:path'

const at = (name) => import(join(process.argv[2], 'packages/oauth', name))
const { ScopePermissionsTransition } = await at('oauth-scopes/dist/scope-permissions-transition.js')
const { SpacePermission } = await at('oauth-scopes/dist/scopes/space-permission.js')
const { listSpacePermissions } = await at('oauth-scopes/dist/atproto-oauth-scope.js')
const { LexiconManager } = await at('oauth-provider/dist/lexicon/lexicon-manager.js')
const { lexiconDocumentSchema } = await import(createRequire(join(process.argv[2], 'packages/lex/lex-resolver/package.json')).resolve('@atproto/lex-document'))
const { buildSpaceAccessRows } = await at('oauth-provider-ui/src/lib/space-access.ts')

const [FORUM, ALBUM] = ['com.example.forum', 'org.other.album']
const [THREAD, REPLY, POST] = ['com.example.thread', 'com.example.reply', 'app.bsky.feed.post']
const [ME, YOU] = ['did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', 'did:web:you.example.com']

// ---- Texts, and how it writes them

const texts = [
  'space', 'space:', 'space?', 'spaces:x.y.z', 'SPACE:x.y.z', `space:${FORUM}`, `space:${FORUM}?`, `space?spaceType=${FORUM}`, `space:${FORUM}?spaceType=${FORUM}`, `space?spaceType=${FORUM}&spaceType=${ALBUM}`, `space?type=${FORUM}`,
  'space:*', 'space:*?authority=*', 'space:%2A', 'space:%2a?authority=%2A', 'space:not-an-nsid', `space:${FORUM}?what=ever`, `space:${FORUM}?&&authority=*&`, `space:%zz`, `space:${FORUM}%`, `space:com.example.for%75m`,
  ...['self', '*', ME, YOU, 'did:web:localhost%3A2583', 'did:web:localhost%253A2583', 'did:key:zabc', 'alice.example.com', '', 'SELF', 'did:plc:', ' self', `${ME}%23x`, `${ME}&authority=${YOU}`, 'self&authority=self'].map((one) => `space:${FORUM}?authority=${one}`),
  ...['*', 'self', 'default', '3kkkkkkkkkk2a', 'a:b~c_d-e.f', 'a%7Eb', '', '.', '..', 'a%2Fb', 'a+b', 'a%2Bb', 'x'.repeat(512), 'x'.repeat(513), 'a&skey=b', '%C3%A9'].map((one) => `space:${FORUM}?skey=${one}`),
  ...[THREAD, '*', `${THREAD}&collection=${REPLY}`, `${THREAD}&collection=${THREAD}`, `${THREAD}&collection=*`, `*&collection=*`, '', 'thread', `${THREAD}&collection=`, `com.example.Thread&collection=com.example.thread&collection=com.example.a&collection=com.example.B`].map((one) => `space:${FORUM}?collection=${one}`),
  ...['read', 'read_self', 'create', 'update', 'delete', '', '*', 'write', 'Read', 'manage', 'read&action=read_self', 'read_self&action=read', 'delete&action=update&action=create&action=read', 'delete&action=update&action=create&action=read&action=read_self', 'delete&action=create&action=delete', 'read&action=x'].map((one) => `space:${FORUM}?action=${one}`),
  ...['create', 'update', 'delete', 'delete&manage=create', 'delete&manage=update&manage=create&manage=update', '', '*', 'read', 'create&manage=x'].map((one) => `space:${FORUM}?manage=${one}`),
  `space?manage=delete&action=update&collection=${THREAD}&collection=${POST}&skey=main&authority=${ME}&spaceType=${ALBUM}`, `space:*?authority=self&skey=*&action=read&action=create&action=update&action=delete`, `space:*?collection=*&manage=create&manage=update&manage=delete`,
]
const parsed = texts.map((text) => {
  let one = null
  // It throws at a `%` that begins no escape.
  try { one = SpacePermission.fromString(text) } catch {}
  return [text, one && one.toString(), one && { kind: one.spaceType, authority: one.authority, key: one.skey, collections: one.collection ?? [], actions: one.action, manages: one.manage ?? [] }]
})

// ---- What an app may do, and what it hears is missing

const targets = [
  [FORUM, ME, 'main'], [FORUM, ME, 'other'], [FORUM, YOU, 'main'], [ALBUM, ME, 'main'], ['*', '*', '*'], [FORUM, '*', '*'], ['*', ME, '*'], [FORUM, ME, '*'], [FORUM, ME, 'a~b:c'], [FORUM, 'did:web:localhost%3A2583', 'main'],
  // Nobody asks for these, but what is said to them has to be no.
  [FORUM, 'self', 'main'], ['*', 'self', '*'],
].map(([spaceType, authority, skey]) => ({ spaceType, authority, skey }))
const actions = [
  { action: 'read_self' }, { action: 'read' }, ...['create', 'update', 'delete'].flatMap((action) => [THREAD, POST, '*'].map((collection) => ({ action, collection }))), ...['create', 'update', 'delete'].map((manage) => ({ manage })),
]
const needs = targets.flatMap((target) => actions.map((action) => [target, action]))
const nothing = new ScopePermissionsTransition('')
const missing = (target, action) => {
  try { nothing.assertSpace(target, action) } catch (error) { return [error.name, error.status, error.message] }
}
const scopes = [
  // From before there were spaces, all at once and each alone.
  '', 'atproto', 'transition:generic', 'transition:email', 'transition:chat.bsky', 'repo:*', `repo:${THREAD}`, 'blob:*/*', `rpc:*?aud=${YOU}%23x`, 'rpc:com.atproto.space.getRecord?aud=*', 'account:repo?action=manage', 'identity:*', 'include:com.example.authFull',
  'atproto transition:generic transition:email transition:chat.bsky repo:* blob:*/* account:email?action=manage account:repo?action=manage account:status?action=manage identity:* include:com.example.authFull',
  // Whose `self` is nobody yet.
  `space:${FORUM}`, 'space:*?collection=*&action=read_self&action=read&action=create&action=update&action=delete&manage=create&manage=update&manage=delete', `space:${FORUM}?authority=self&collection=*`,
  ...['*', FORUM].flatMap((kind) => ['*', ME].flatMap((who) => [
    '', '&skey=main', '&collection=*', `&collection=${THREAD}`, `&collection=${THREAD}&collection=${POST}&skey=main`, '&action=read', '&action=read_self', `&action=read_self&collection=${THREAD}`, `&action=create&collection=${THREAD}`, '&action=update&collection=*', '&action=delete&action=read&collection=*',
    '&manage=create', '&manage=update&manage=delete', '&action=read_self&manage=delete',
  ].map((rest) => `space:${kind}?authority=${who}${rest}`))),
  // What one allows of the one half and another of the other isn't the whole.
  `space:${FORUM}?authority=${ME}&action=create space:${ALBUM}?authority=${ME}&collection=*`, `atproto space:${FORUM}?authority=${ME}&skey=main&action=read space:${FORUM}?authority=${ME}&skey=other&collection=*`, `transition:generic space:${FORUM}?authority=${YOU}&action=read`,
  `space:${FORUM}?authority=did:web:localhost%3A2583`, `space:${FORUM}?authority=did:web:localhost%253A2583`,
]
const allowed = scopes.map((scope) => {
  const permissions = new ScopePermissionsTransition(scope)
  return [scope, needs.flatMap(([target, action], number) => permissions.allowsSpace(target, action) ? [number] : [])]
})

// ---- What stands in the token

const spaceOf = (spaceType, more = {}) => ({ type: 'permission', resource: 'space', spaceType, ...more })
const sets = {
  'com.example.authFull': [spaceOf(FORUM), { type: 'permission', resource: 'repo', collection: [THREAD] }, spaceOf('com.example.deep.er.room', { authority: '*', collection: [POST], action: ['create', 'read'], manage: ['delete', 'create'] })],
  'com.example.authOwn': [spaceOf(FORUM, { authority: 'self', skey: '*', action: ['delete', 'update', 'create', 'read'] }), spaceOf(FORUM, { authority: YOU, skey: 'main', action: ['read_self', 'read_self'], collection: [THREAD, POST, THREAD] }), spaceOf(FORUM, { manage: ['update'], action: ['read_self'] })],
}
// What a set can't have, each beside something that it can: another domain's type, all types, what isn't right.
const odd = [
  spaceOf(ALBUM), spaceOf('*'), spaceOf('*', { authority: '*' }), spaceOf('com.example'), spaceOf('com.examples.x'), spaceOf([FORUM]), spaceOf(undefined), { ...spaceOf(undefined), spacetype: FORUM }, spaceOf(FORUM, { collection: [] }), spaceOf(FORUM, { collection: THREAD }), spaceOf(FORUM, { collection: [THREAD, 1] }),
  spaceOf(FORUM, { action: [] }), spaceOf(FORUM, { action: 'read' }), spaceOf(FORUM, { action: ['read', 'x'] }), spaceOf(FORUM, { manage: [] }), spaceOf(FORUM, { manage: 'create' }), spaceOf(FORUM, { manage: ['read'] }), spaceOf(FORUM, { authority: ['*'] }), spaceOf(FORUM, { authority: 'x' }),
  spaceOf(FORUM, { skey: 1 }), spaceOf(FORUM, { skey: true }), spaceOf(FORUM, { skey: 'a/b' }), spaceOf(FORUM, { skey: ['main'] }), spaceOf(FORUM, { what: 1 }), spaceOf(FORUM, { description: 'x' }), spaceOf(FORUM, { inheritAud: true }), spaceOf(FORUM, { x: null }), spaceOf(FORUM, { x: {} }), spaceOf('com.EXAMPLE.forum'),
  spaceOf(FORUM, { collection: ['*', THREAD] }), spaceOf(FORUM, { collection: ['*'], authority: '*', skey: '*', manage: ['create', 'update', 'delete'], action: ['read_self', 'read', 'create', 'update', 'delete'] }),
]
odd.forEach((one, number) => { sets[`com.example.odd${number}`] = [one, { type: 'permission', resource: 'repo', collection: [THREAD] }] })
const typeOf = (collections, more = {}) => ({ type: 'space', key: 'any', collections, ...more })
const document = (id, main, more = {}) => JSON.parse(JSON.stringify({ $type: 'com.atproto.lexicon.schema', lexicon: 1, id, defs: { main }, ...more }))
const mains = {
  [FORUM]: typeOf([THREAD, REPLY, THREAD]), [ALBUM]: typeOf([POST], { title: 'Albums', description: 'x', key: 'literal:self' }), 'com.example.empty': typeOf([]),
  // None of these is a type, but for the last two, which are right in all that we read.
  'com.example.all': typeOf(['*']), 'com.example.nothing': typeOf(undefined), 'com.example.text': typeOf(THREAD), 'com.example.odd': typeOf([THREAD, 'x']), 'com.example.number': typeOf([1]), 'com.example.record': { type: 'record', key: 'any', record: { type: 'object', properties: {} } },
  'com.example.authNone': { type: 'permission-set', permissions: [] }, 'com.example.keyless': typeOf([THREAD], { key: undefined }), 'com.example.titled': typeOf([THREAD], { title: '' }),
}
for (const [name, permissions] of Object.entries(sets)) mains[name] = { type: 'permission-set', permissions }
const lexicons = Object.entries(mains).map(([name, main]) => [name, document(name, main)])
lexicons.push(['com.example.misnamed', document('com.example.other', typeOf([THREAD]))], ['com.example.newer', document('com.example.newer', typeOf([THREAD]), { lexicon: 2 })])
const read = new Map(lexicons.map(([name, text]) => [name, lexiconDocumentSchema.safeParse(text)]).filter(([name, { success, value }]) => success && value.id === name).map(([name, { value }]) => [name, value]))
// As its resolver would have it, which the manager asks for the lexicon of a name.
class Known extends LexiconManager {
  constructor() {
    super({}, {})
    this.lexiconGetter = { get: async (name) => ({ lexicon: read.get(name) ?? null }) }
  }
}
const issued = []
for (const scope of [
  'atproto', `atproto space:${FORUM}`, `atproto space:${FORUM}?collection=${POST}`, `space:${FORUM}?authority=* atproto`, `atproto space:${ALBUM}?action=read`, `atproto space:${ALBUM}?skey=main&manage=delete`, 'atproto space:com.example.empty', 'atproto space:com.example.empty?authority=*', ...lexicons.flatMap(([name]) => [`atproto space:${name}`, `atproto include:${name}`]),
  'atproto space:com.example.unknown', 'atproto include:com.example.unknown', 'atproto space:com.example.unknown?collection=*', 'atproto space:*', 'atproto space:*?authority=*', `atproto space:*?collection=${POST}&action=delete`, `atproto space?spaceType=${FORUM}&collection=${THREAD}&collection=${POST}`, `atproto space?authority=*&spaceType=${FORUM}&collection=${THREAD}&collection=${POST}`,
  `atproto space:${FORUM}?authority=${YOU}&action=delete&action=read`, 'repo:x.y.z include:com.example.authFull atproto', `include:com.example.authOwn atproto space:${FORUM} include:com.example.authFull space:${FORUM}`,
]) issued.push([scope, ME, await new Known().buildTokenScope(scope, ME).catch(() => null)])

// ---- How much its page warns

const shown = [...scopes.filter((scope) => scope.includes('space:')), ...issued.flatMap(([, , scope]) => (scope?.includes('space:') ? [scope] : []))].map((scope) => [
  scope,
  buildSpaceAccessRows(listSpacePermissions(scope), { userDid: ME }).map(({ type, authority, skey, level, read, readSelf, manage, writes }) => ({ kind: type, authority, key: skey, level, reads: read ? 'all' : readSelf ? 'own' : 'none', manages: [...manage].sort(), writes: [...writes].map(([name, cell]) => [name, cell.create, cell.update, cell.delete]) })),
])

console.log(JSON.stringify({ me: ME, texts: parsed, needs: needs.map(([target, action]) => [target, action, missing(target, action)]), allowed, lexicons, issued, shown }, null, 1))
