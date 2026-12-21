// What the reference lets an app do with its scopes, and which scope it says is missing. Writes needs.json.
//
//   node needs.mjs REFERENCE > needs.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read.
import { join } from 'node:path'

const { ScopePermissionsTransition } = await import(join(process.argv[2], 'packages/oauth/oauth-scopes/dist/scope-permissions-transition.js'))

const [POST, LIKE] = ['app.bsky.feed.post', 'app.bsky.feed.like']
const [VIEW, CHAT] = ['did:web:api.bsky.app#bsky_appview', 'did:web:api.bsky.chat#bsky_chat']
const scopes = [
  'atproto', 'transition:generic', 'transition:email', 'transition:chat.bsky', 'atproto transition:generic transition:chat.bsky', '', 'what:ever', 'atproto  repo:*',
  'repo:*', 'repo:*?action=create', `repo:${POST}`, `repo:${POST}?action=delete`, `repo?collection=${POST}&collection=${LIKE}&action=update&action=create`, `repo:${POST}?action=create repo:${LIKE}?action=delete`, `repo?collection=*&collection=${POST}`,
  'blob:*/*', 'blob:image/*', 'blob:image/png', 'blob?accept=image/png&accept=video/*', 'blob:text/plain;charset=utf-8',
  `rpc:${LIKE}?aud=*`, `rpc:${LIKE}?aud=${VIEW.replace('#', '%23')}`, `rpc:*?aud=${VIEW.replace('#', '%23')}`, `rpc?lxm=${LIKE}&lxm=chat.bsky.convo.getLog&aud=*`, 'rpc:*?aud=*', `rpc:*?aud=${VIEW}`,
  'account:email', 'account:email?action=manage', 'account:repo', 'account:repo?action=manage', 'account:status?action=manage', 'account:email?action=read&action=manage',
  'identity:handle', 'identity:*', 'include:app.bsky.authFull',
]
const needs = [
  ...[POST, LIKE, 'com.example.note'].flatMap((collection) => ['create', 'update', 'delete'].map((action) => ['Repo', { collection, action }])),
  ...['image/png', 'image/svg+xml', 'IMAGE/PNG', 'video/mp4', 'text/plain', 'image/*', '*/*', 'image', 'image/', '/png', 'image/png/x', 'image/p ng', '', "x/a!~'()=;?&#%é"].map((mime) => ['Blob', { mime }]),
  ...[VIEW, CHAT, 'did:web:api.bsky.app', 'did:web:localhost%3A3000#x', "did:web:a.zz#~!$&'()*+,;=:@/?"].flatMap((aud) => [LIKE, POST, 'chat.bsky.convo.getLog', 'chat.bskyx.y', '*'].map((lxm) => ['Rpc', { aud, lxm }])),
  ...['email', 'repo', 'status'].flatMap((attr) => ['read', 'manage'].map((action) => ['Account', { attr, action }])),
  ['Identity', { attr: 'handle' }], ['Identity', { attr: '*' }],
]
const nothing = new ScopePermissionsTransition('')
const missing = ([kind, options]) => {
  try {
    nothing[`assert${kind}`](options)
  } catch (error) {
    return [error.name, error.status, error.message]
  }
}
console.log(JSON.stringify({
  needs: needs.map((need) => [...need, missing(need)]),
  allowed: scopes.map((scope) => {
    const permissions = new ScopePermissionsTransition(scope)
    return [scope, needs.flatMap(([kind, options], number) => permissions[`allows${kind}`](options) ? [number] : [])]
  }),
}, null, 1))
