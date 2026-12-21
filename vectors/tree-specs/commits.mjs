// Prints what is in the commit blocks of ../tree/sequences.jsonl that their CIDs don't show: node commits.mjs FOLDER < sequences.jsonl > commits.txt
//
// FOLDER is one where `npm install @atproto/repo@0.12.2 @atproto/crypto` ran. The signatures are deterministic, so the reference makes the
// same ones again, and each block that it makes has the CID that sequences.jsonl gives. Each line: rev, root, signature in hex, the block's CID.
import { createRequire } from 'node:module'
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'

const load = async (name) => import(pathToFileURL(createRequire(process.argv[2] + '/x.js').resolve(name)))
const { signCommit, blockMap, BlockMap } = await load('@atproto/repo')
const { Secp256k1Keypair } = await load('@atproto/crypto')
const { parseCid } = await load('@atproto/lex-data').catch(() => ({}))
const { CID } = await load('multiformats/cid').catch(() => ({}))
const toCid = parseCid ?? ((text) => CID.parse(text))

for await (const line of createInterface({ input: process.stdin })) {
  const run = JSON.parse(line)
  const keypair = await Secp256k1Keypair.import(run.key)
  for (const commit of run.commits) {
    if (!commit.commit) continue
    const signed = await signCommit({ did: run.did, version: 3, rev: commit.rev, data: toCid(commit.root), prev: null }, keypair)
    const made = (await new BlockMap().add(signed)).toString()
    if (made !== commit.commit) throw new Error(`${made} and not ${commit.commit}`)
    console.log(commit.rev, commit.root, Buffer.from(signed.sig).toString('hex'), made)
  }
}
