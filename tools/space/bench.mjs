// The times of bench.rs, for the reference's library: node bench.mjs ATPROTO
import { pathToFileURL } from 'node:url'

const load = (path) => import(pathToFileURL(`${process.argv[2]}/packages/${path}`))
const { P256Keypair, Secp256k1Keypair } = await load('crypto/dist/index.js')
const space = await load('space/dist/index.js')
const { encode } = await load('lex/lex-cbor/dist/index.js')
const { cidForCbor } = await load('lex/lex-data/dist/index.js')
const { TID } = await load('common/dist/index.js')

const time = async (name, unit, scale, rounds, batch, run) => {
  let best = Infinity
  for (let i = 0; i < rounds; i++) {
    const start = process.hrtime.bigint()
    for (let j = 0; j < batch; j++) await run()
    best = Math.min(best, Number(process.hrtime.bigint() - start) / batch)
  }
  console.log(`${name.padEnd(62)} ${(best / scale).toFixed(2).padStart(9)} ${unit}`)
}

const cids = await Promise.all(Array.from({ length: 1000 }, (_, i) => cidForCbor(Buffer.from([i, i >> 8, 0, 0]))))
const repo = new space.RepoCommit()
await time('1,000 set-hash updates, each an addition', 'ms', 1e6, 50, 1, () => {
  for (const cid of cids) repo.add('app.bsky.group.message', '3jui7kd54zh2y', cid)
})
await time('the digest of a set hash', 'us', 1e3, 200, 20, () => repo.setHash.digest())

const [account, authority, holder] = [await P256Keypair.import(Buffer.alloc(32, 1)), await Secp256k1Keypair.import(Buffer.alloc(32, 2)), await P256Keypair.import(Buffer.alloc(32, 3))]
const where = 'at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default'
const did = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const commit = { ver: 1, repo: did, space: where, rev: '3jui7kd54zh2y', data: Buffer.alloc(32, 7) }
const asked = space.formatMacRequest(space.COMMIT_MAC_PROFILE, holder.did())
const request = space.parseMacRequest(asked, space.COMMIT_MAC_PROFILE)
const sharedSecret = space.decapsulate(account, request.keyShare)
await time("an answer's MAC, once its secret is known", 'us', 1e3, 200, 50, () => space.createCommitMacHeaders(commit, { ...request, sharedSecret }))
await time('one MAC: the request read, the secret found, three headers', 'us', 1e3, 200, 5, () => {
  const request = space.parseMacRequest(asked, space.COMMIT_MAC_PROFILE)
  return space.createCommitMacHeaders(commit, { ...request, sharedSecret: space.decapsulate(account, request.keyShare) })
})

const credential = await space.createSpaceCredential({ iss: 'did:plc:44ybard66vv44zksje25o7dz', sub: where, keyId: holder.did(), keypair: authority })
const { headers } = await space.createSpaceSigHeaders({ authorization: `Atproto-Space-Credential ${credential}`, audience: did, keypair: holder })
await time("one credential's check: its token and the request's signature", 'us', 1e3, 200, 5, async () => {
  const { payload } = await space.verifySpaceToken('credential', credential, { getSigningKey: () => authority.did(), sub: where })
  await space.verifyCredentialSig(headers, payload.cnf.kid)
})
await time('a credential made', 'us', 1e3, 200, 5, () => space.createSpaceCredential({ iss: 'did:plc:44ybard66vv44zksje25o7dz', sub: where, keyId: holder.did(), keypair: authority }))

const bytes = encode({ $type: 'app.bsky.group.message', text: 'x'.repeat(150), createdAt: '2026-12-22T00:00:00.000Z' })
const cid = await cidForCbor(bytes)
const records = Array.from({ length: 10_000 }, (_, i) => ({ collection: 'app.bsky.group.message', rkey: TID.fromTime(1_700_000_000_000_000 + i, 0).toString(), bytes, cid }))
const made = space.RepoCommit.fromRecords(records).toCommit(commit)
const write = async () => {
  const parts = []
  for await (const part of space.writeRepoStar(made, records)) parts.push(part)
  return Buffer.concat(parts)
}
const archive = await write()
await time('an archive of 10,000 records written', 'ms', 1e6, 5, 1, write)
await time('and read, in pieces of 64 KiB', 'ms', 1e6, 3, 1, async () => {
  const pieces = []
  for (let at = 0; at < archive.length; at += 65536) pieces.push(archive.subarray(at, at + 65536))
  const { records } = await space.readRepoStar(pieces)
  let count = 0
  for await (const _ of records) count++
  if (count !== 10_000) throw new Error('some are missing')
})
