// New DIDs as the reference makes them, with the end of each, from keys that are given. Writes genesis.json.
//
//   node genesis.mjs REFERENCE > genesis.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a.
import { createHash } from 'node:crypto'
import { createRequire } from 'node:module'
import { join } from 'node:path'

const require = createRequire(join(process.argv[2], 'packages/pds/package.json'))
const plc = await import(require.resolve('@did-plc/lib'))
const { Secp256k1Keypair, P256Keypair } = await import(require.resolve('@atproto/crypto'))
const { cidForCbor } = await import(require.resolve('@atproto/common'))

const secret = (name) => createHash('sha256').update(name).digest()
const cases = []
for (let i = 0; i < 24; i++) {
  const secrets = Object.fromEntries(['rotation', 'signing', 'kem', 'recovery', 'own'].map((name) => [name, secret(`${name} ${i}`)]))
  const rotation = await Secp256k1Keypair.import(secrets.rotation)
  const signing = await Secp256k1Keypair.import(secrets.signing)
  const kem = await P256Keypair.import(secrets.kem)
  // The server's own recovery key, and one that whoever signs up brings
  const recovery = i % 2 ? (await Secp256k1Keypair.import(secrets.recovery)).did() : null
  const own = i % 3 ? null : (await P256Keypair.import(secrets.own)).did()
  const handle = `user${i}.pds.test`
  const pds = i % 4 ? 'https://pds.test' : `https://pds${i}.example.com`
  // api/com/atproto/server/createAccount.ts, formatDidAndPlcOp
  const rotationKeys = [rotation.did()]
  if (recovery) rotationKeys.unshift(recovery)
  if (own) rotationKeys.unshift(own)
  const { op, did } = await plc.createOp({ signingKey: signing.did(), kemKey: kem.did(), rotationKeys, handle, pds, signer: rotation })
  const prev = await cidForCbor(op)
  const end = await plc.tombstoneOp(prev, rotation)
  await plc.validateOperationLog(did, [op])
  const hex = (name) => secrets[name].toString('hex')
  cases.push({ rotation: hex('rotation'), signing: hex('signing'), kem: hex('kem'), recovery, own, handle, pds, did, operation: op, cid: prev.toString(), tombstone: end })
}
console.log('[' + cases.map((it) => '\n' + JSON.stringify(it)).join(',') + '\n]')
