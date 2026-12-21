// Adds what the reference makes of the commits that gen wrote: gen SEED COUNT | node ref.mjs FOLDER > sequences.jsonl
//
// FOLDER is one where `npm install @atproto/repo@0.12.2 @atproto/crypto` ran. For each commit it adds `rev`, the CID of the
// commit block (signed by `key`), and SHA-256s of lists of CIDs, with a line for each: `order`, the tree's new nodes as the
// reference orders them, and `slice`, all that it sends to the firehose, sorted, which are so many `blocks`. `bytes` is the
// size that it limits. `proof` is the way to the first write's key, from the root. A commit that is made a write at a time (below) has none of these.
import { createHash } from 'node:crypto'
import { createRequire } from 'node:module'
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'

const load = async (name) => import(pathToFileURL(createRequire(process.argv[2] + '/x.js').resolve(name)))
const { Repo, MemoryBlockstore, BlockMap } = await load('@atproto/repo')
const { Secp256k1Keypair } = await load('@atproto/crypto')
const { decode } = await load('@atproto/lex-cbor')

const key = '11'.repeat(32)
const did = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const keypair = await Secp256k1Keypair.import(key)
const rootOf = async (data) => decode(data.newBlocks.get(data.cid)).data.toString()
const digest = (cids) => createHash('sha256').update(cids.map(String).join('\n')).digest('hex')

for await (const line of createInterface({ input: process.stdin })) {
  const run = JSON.parse(line)
  let repo = await Repo.create(new MemoryBlockstore(), did, keypair, [])
  Object.assign(run, { did, key, rev: repo.commit.rev, commit: repo.cid.toString() })
  const keys = new Set()
  for (const commit of run.commits) {
    const writes = commit.writes.map(([action, path, n]) => {
      const [collection, rkey] = path.split('/')
      return { action, collection, rkey, record: action === 'delete' ? undefined : { n } }
    })
    let isEmptied = false
    for (const [action, path] of commit.writes) {
      if (action === 'delete') keys.delete(path)
      else keys.add(path)
      isEmptied ||= keys.size === 0
    }
    const data = await repo.formatCommit(writes, keypair)
    if ((await rootOf(data)) !== commit.root) {
      // A commit that removes the last key and then adds one is made here a write at a time, and the root after the last one has to be the same.
      if (!isEmptied) throw new Error(`the reference has ${await rootOf(data)} and atmos ${commit.root}`)
      for (const write of writes) repo = await repo.applyCommit(await repo.formatCommit(write, keypair))
      if (repo.data.pointer.toString() !== commit.root) throw new Error('the reference has another root a write at a time')
      continue
    }
    // The rest is what the reference's PDS does (transactor.ts and events.ts). Its diff leaves out a record that only moved to
    // another key, and the PDS puts that back. It does so for each write, and here it is for the last one of each key.
    const last = new Map(commit.writes.map(([action, path, n]) => [path, action === 'delete' ? null : n]))
    for (const n of last.values()) if (n !== null) await data.relevantBlocks.add({ n })
    const send = new BlockMap()
    send.addBlocks(data.newBlocks)
    send.addBlocks(data.relevantBlocks)
    const isNode = (block) => block[0] === 0xa2
    commit.rev = data.rev
    commit.commit = data.cid.toString()
    commit.order = digest([...data.newBlocks].filter((e) => isNode(e.bytes)).map((e) => e.cid))
    commit.slice = digest(send.cids().map(String).sort())
    commit.blocks = send.size
    commit.bytes = data.relevantBlocks.byteSize
    repo = await repo.applyCommit(data)
    const [, first] = commit.writes[0]
    const way = await repo.data.cidsForPath(first)
    commit.proof = digest(last.get(first) === null ? way : way.slice(0, -1)) // less the record
  }
  console.log(JSON.stringify(run))
}
