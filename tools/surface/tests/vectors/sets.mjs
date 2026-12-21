// What the reference makes of permission sets: which scopes an app gets for one, and which proof of a set's lexicon it takes. Writes sets.json.
//
//   node sets.mjs REFERENCE > sets.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read. Its resolver runs here with a `fetch` that knows one DID document
// and one CAR file, so nothing goes out. The keys are random, so each run writes other proofs.
import { createRequire } from 'node:module'
import { join } from 'node:path'

const from = (folder) => createRequire(join(process.argv[2], 'packages', folder, 'package.json'))
const [resolver, repo] = [from('lex/lex-resolver'), from('repo')]
const { LexResolver } = await import(resolver.resolve('@atproto/lex-resolver'))
const { lexiconDocumentSchema } = await import(resolver.resolve('@atproto/lex-document'))
const { cborEncode, cidForLex } = await import(repo.resolve('@atproto/lex-cbor'))
const { cidForRawBytes } = await import(repo.resolve('@atproto/lex-data'))
const { P256Keypair, Secp256k1Keypair } = await import(repo.resolve('@atproto/crypto'))
const { MST, MemoryBlockstore, blocksToCarFile, BlockMap, signCommit } = await import(repo.resolve('@atproto/repo'))
const { IncludeScope } = await import(join(process.argv[2], 'packages/oauth/oauth-scopes/dist/index.js'))

const COLLECTION = 'com.atproto.lexicon.schema'
const SET = 'com.example.authFull'
const VIEW = 'did:web:api.example.com#view'

// ---- What a set lists

const document = (permissions, more = {}) => ({ $type: COLLECTION, lexicon: 1, id: SET, defs: { main: { type: 'permission-set', permissions, ...more } } })
const repoOf = (collection, more = {}) => ({ type: 'permission', resource: 'repo', collection, ...more })
const rpcOf = (lxm, more = {}) => ({ type: 'permission', resource: 'rpc', lxm, ...more })
const [A, B, C] = ['com.example.a', 'com.example.b', 'com.example.deep.er.c']
const plain = `include:${SET}`
const named = `${plain}?aud=${VIEW.replace('#', '%23')}`
const lists = [
  ['one collection', plain, document([repoOf([A])])],
  ['several, out of order and twice', plain, document([repoOf([C, B, A, B])])],
  ['one, twice', plain, document([repoOf([A, A])])],
  ['actions', plain, document([repoOf([A], { action: ['create'] }), repoOf([A, B], { action: ['delete', 'create'] }), repoOf([A], { action: ['delete', 'update', 'create'] })])],
  ['an action twice', plain, document([repoOf([A], { action: ['update', 'update'] })])],
  ['no action', plain, document([repoOf([A], { action: [] })])],
  ['an unknown action', plain, document([repoOf([A], { action: ['create', 'read'] }), repoOf([B])])],
  ['an action that is no list', plain, document([repoOf([A], { action: 'create' })])],
  ['no collection', plain, document([repoOf([]), { type: 'permission', resource: 'repo' }, repoOf([B])])],
  ['a collection that is no list', plain, document([repoOf(A)])],
  ['all collections', plain, document([repoOf(['*']), repoOf([A, '*'])])],
  ['the name of the set itself', plain, document([repoOf([SET])])],
  ['a domain beside, one above, and one that only begins like it', plain, document([repoOf(['com.other.a']), repoOf(['com.example']), repoOf(['com.examples.a']), repoOf(['com.EXAMPLE.a'])])],
  ['one of another domain among others', plain, document([repoOf([A, 'com.other.b']), rpcOf([A, 'com.other.b'], { aud: '*' }), repoOf([B])])],
  ['no NSID', plain, document([repoOf(['com.example.']), repoOf(['com.example.a b']), repoOf(['com.example.1a']), repoOf([1])])],
  ['more members', plain, document([repoOf([A], { description: 'x' }), rpcOf([A], { aud: '*', title: 'x' }), repoOf([B])])],
  ['any service', plain, document([rpcOf([B, A], { aud: '*' }), rpcOf([A], { aud: '*' })])],
  ['any service, for an app that names one', named, document([rpcOf([B, A], { aud: '*' })])],
  ['a service of its own', named, document([rpcOf([A], { aud: VIEW })])],
  ['no service', named, document([rpcOf([A])])],
  ['the service that the app names', named, document([rpcOf([C, A], { inheritAud: true }), rpcOf([B], { inheritAud: true })])],
  ['the same, but the app names none', plain, document([rpcOf([A], { inheritAud: true }), repoOf([B])])],
  ['both', named, document([rpcOf([A], { inheritAud: true, aud: '*' }), rpcOf([A], { inheritAud: true, aud: VIEW }), rpcOf([A], { inheritAud: false, aud: '*' })])],
  ['inheritAud that is something else', named, document([rpcOf([A], { inheritAud: false }), rpcOf([A], { inheritAud: 'true' }), rpcOf([A], { inheritAud: 1 })])],
  ['a list of services', named, document([rpcOf([A], { aud: ['*'] })])],
  ['all methods', named, document([rpcOf(['*'], { inheritAud: true }), rpcOf(['*'], { aud: '*' })])],
  ['no method', named, document([rpcOf([], { aud: '*' }), { type: 'permission', resource: 'rpc', aud: '*' }])],
  ['what a set can\'t have', plain, document([{ type: 'permission', resource: 'blob', accept: ['*/*'] }, { type: 'permission', resource: 'identity', attr: '*' }, { type: 'permission', resource: 'account', attr: 'email' }, { type: 'permission', resource: 'include', nsid: SET }, { type: 'permission', resource: 'what', ever: 1 }, repoOf([A])])],
  ['nothing', plain, document([])],
  ['titles', plain, document([repoOf([A])], { title: 'All of it', 'title:lang': { de: 'Alles' }, detail: 'x', 'detail:lang': { de: 'x' }, description: 'x' })],
  ['more about the set', plain, document([repoOf([A])], { what: 'ever' })],
  ['the order', `atproto ${plain} blob:*/*`, document([rpcOf([A], { aud: '*' }), repoOf([B])])],
  ['twice, with and without a service', `${named} atproto repo:x.y.z ${plain}`, document([rpcOf([A], { inheritAud: true }), repoOf([B])])],
  ['another type of permission', plain, document([{ ...repoOf([A]), type: 'permissions' }])],
  ['no resource', plain, document([{ type: 'permission', collection: [A] }])],
  ['an empty resource', plain, document([{ type: 'permission', resource: '', collection: [A] }])],
  ['a permission that is a text', plain, document(['repo'])],
  ['null in a permission', plain, document([repoOf([A], { x: null })])],
  ['a map in a permission', plain, document([repoOf([A]), { type: 'permission', resource: 'what', x: {} }])],
  ['a list in a list', plain, document([repoOf([A]), { type: 'permission', resource: 'what', x: [[1]] }])],
  ['no list of permissions', plain, document(undefined)],
  ['permissions that are a map', plain, document({})],
  ['a title that is a number', plain, document([repoOf([A])], { title: 1 })],
  ['a query', plain, { ...document([]), defs: { main: { type: 'query' } } }],
  ['a query with permissions', plain, { ...document([]), defs: { main: { type: 'query', permissions: [repoOf([A])] } } }],
  ['no main', plain, { ...document([]), defs: {} }],
  ['a set that isn\'t main', plain, { ...document([]), defs: { other: { type: 'permission-set', permissions: [repoOf([A])] } } }],
  ['something wrong beside it', plain, { ...document([]), defs: { ...document([repoOf([A])]).defs, other: { type: 'what' } } }],
  ['version 2', plain, { ...document([repoOf([A])]), lexicon: 2 }],
  ['another name', plain, { ...document([repoOf([A])]), id: 'com.example.authOther' }],
  ['no name', plain, { ...document([repoOf([A])]), id: undefined }],
]
const without = (value) => JSON.parse(JSON.stringify(value))
const listed = lists.map(([name, scope, record]) => {
  record = without(record)
  const { success, value } = lexiconDocumentSchema.safeParse(record)
  const isSet = success && value.id === SET && value.defs.main?.type === 'permission-set'
  // As LexiconManager.buildTokenScope puts them together.
  const [includes, others] = [[], []]
  for (const one of scope.split(' ')) (IncludeScope.fromString(one) ? includes : others).push(one)
  const all = isSet ? [...includes.flatMap((one) => IncludeScope.fromString(one).toScopes(value.defs.main)), ...others] : null
  return [name, scope, record, all && all.join(' ')]
})

// ---- The proof of a lexicon

const DID = 'did:web:example.com'
const [mine, other, k256] = [await P256Keypair.create(), await P256Keypair.create(), await Secp256k1Keypair.create()]
const record = without(document([repoOf([A])]))
const ORDER = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551n

/** A repository with these records, and the CAR file for one of them, as `com.atproto.sync.getRecord` gives it. */
const proof = async ({ records = { [`${COLLECTION}/${SET}`]: record }, path = `${COLLECTION}/${SET}`, by = mine, did = DID, version = 3, change = () => {}, resign = (commit) => commit, roots, name = cidForLex }) => {
  const store = new MemoryBlockstore()
  const blocks = new BlockMap()
  let tree = await MST.create(store)
  for (const [key, value] of Object.entries(records)) {
    const cid = await name(value)
    if (key === path) blocks.set(cid, cborEncode(value))
    tree = await tree.add(key, cid)
  }
  const { root: data, blocks: nodes } = await tree.getUnstoredBlocks()
  const onPath = new Set((await tree.cidsForPath(path)).map(String))
  for (const { cid, bytes } of nodes) if (onPath.has(String(cid))) blocks.set(cid, bytes)
  const commit = resign(await signCommit({ did, version, data, rev: '3kkkkkkkkkk2a', prev: null }, by))
  const root = await cidForLex(commit)
  blocks.set(root, cborEncode(commit))
  await change({ blocks, root, data, record: await name(records[path] ?? {}) })
  const file = Buffer.from(await blocksToCarFile(root, blocks))
  if (!roots) return file
  // Its writer knows one root only. The header is as long as its first byte says.
  const header = Buffer.from(cborEncode({ version: 1, roots: roots(root) }))
  if (file[0] > 127 || header.length > 127) throw new Error('a longer header')
  return Buffer.concat([Buffer.from([header.length]), header, file.subarray(1 + file[0])])
}
const many = { [`${COLLECTION}/${SET}`]: record }
for (let number = 0; number < 400; number++) many[`com.example.note/${number}`] = { number }

const high = (commit) => {
  const sig = Buffer.from(commit.sig)
  const s = ORDER - BigInt(`0x${sig.subarray(32).toString('hex')}`)
  return { ...commit, sig: Buffer.concat([sig.subarray(0, 32), Buffer.from(s.toString(16).padStart(64, '0'), 'hex')]) }
}
const broken = async (car, at) => { car = Buffer.from(await car); car[at < 0 ? car.length + at : at] ^= 1; return car }
const proofs = [
  ['a record', mine, await proof({})],
  ['one of many', mine, await proof({ records: many })],
  ['a K-256 key', k256, await proof({ by: k256 })],
  ['another key', mine, await proof({ by: other })],
  ['another repository', mine, await proof({ did: 'did:web:other.example.com' })],
  ['a record that isn\'t there', mine, await proof({ records: { 'com.example.note/1': {} } })],
  ['one of another collection', mine, await proof({ records: { [`com.example.note/${SET}`]: record }, path: `com.example.note/${SET}` })],
  ['without the record', mine, await proof({ change: ({ blocks, record }) => blocks.delete(record) })],
  ['without the tree', mine, await proof({ change: ({ blocks, data }) => blocks.delete(data) })],
  ['without the commit', mine, await proof({ change: ({ blocks, root }) => blocks.delete(root) })],
  ['a block that is something else', mine, await broken(proof({}), -1)],
  ['a file that ends too early', mine, (await proof({})).subarray(0, -1)],
  ['another block besides', mine, await proof({ change: async ({ blocks }) => blocks.set(await cidForLex({ x: 1 }), cborEncode({ x: 1 })) })],
  ['the other s', mine, await proof({ resign: high })],
  ['a commit that was changed after it was signed', mine, await proof({ resign: (commit) => ({ ...commit, rev: '3kkkkkkkkkk2b' }) })],
  ['a commit without a signature', mine, await proof({ resign: ({ sig, ...commit }) => commit })],
  ['version 2', mine, await proof({ version: 2 })],
  ['a record of another type', mine, await proof({ records: { [`${COLLECTION}/${SET}`]: { ...record, $type: 'com.example.note' } } })],
  ['a record without a type', mine, await proof({ records: { [`${COLLECTION}/${SET}`]: { ...record, $type: undefined } } }).catch(() => null)],
  ['another lexicon under its name', mine, await proof({ records: { [`${COLLECTION}/${SET}`]: { ...record, id: 'com.example.authOther' } } })],
  ['one root as we write it', mine, await proof({ roots: (root) => [root] })],
  ['two roots', mine, await proof({ roots: (root) => [root, root] })],
  ['no root', mine, await proof({ roots: () => [] })],
  ['a record that says it is mere bytes', mine, await proof({ name: (value) => cidForRawBytes(cborEncode(value)) })],
  ['nothing', mine, Buffer.alloc(0)],
].filter(([, , car]) => car)

const verdict = async (key, car) => {
  const didDocument = {
    id: DID,
    verificationMethod: [{ id: `${DID}#atproto`, type: 'Multikey', controller: DID, publicKeyMultibase: key.did().slice('did:key:'.length) }],
    service: [{ id: '#atproto_pds', type: 'AtprotoPersonalDataServer', serviceEndpoint: 'https://pds.example.com' }],
  }
  const found = new LexResolver({
    hooks: { onResolveAuthority: () => DID },
    fetch: async (input, init) => {
      const url = new URL(new Request(input, init).url)
      if (url.href === 'https://example.com/.well-known/did.json') return Response.json(didDocument)
      const asked = ['did', 'collection', 'rkey'].map((name) => url.searchParams.get(name)).join(' ')
      if (url.origin + url.pathname !== 'https://pds.example.com/xrpc/com.atproto.sync.getRecord' || asked !== `${DID} ${COLLECTION} ${SET}`) throw new TypeError('fetch failed')
      return new Response(car, { headers: { 'Content-Type': 'application/vnd.ipld.car' } })
    },
  })
  try {
    const { lexicon } = await found.get(SET)
    return IncludeScope.fromString(plain).toScopes(lexicon.defs.main).join(' ')
  } catch (error) {
    let why = error
    while (why.cause) why = why.cause
    return { error: why.message }
  }
}
const proven = []
for (const [name, key, car] of proofs) proven.push([name, key.did(), car.toString('base64'), await verdict(key, car)])

console.log(JSON.stringify({ set: SET, did: DID, listed, proven }, null, 1))
