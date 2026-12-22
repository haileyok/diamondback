// The script from Bluesky's documentation of moving an account, with the reference's own client:
// https://github.com/bluesky-social/pds/blob/main/ACCOUNT_MIGRATION.md#example-code
//
//   node script.mjs REFERENCE <<< JSON     with oldUrl, newUrl, handle, password, newHandle, newEmail, newPassword, code (a program that prints the code from the mail), and
//                                          `like`: `docs` for the script as it is, or `airport` for what the web tool of that name does (https://github.com/Turtlepaw/airport,
//                                          routes/api/migrate), whose uploads say no type and stop at a blob without a length
//
// What the script leaves to whoever runs it is here: the code from the mail, and an account that is taken down (allowTakendown).
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const from = (path) => import(pathToFileURL(resolve(process.argv[2], 'packages', path)).href)
const { AtpAgent } = await from('api/dist/index.js')
const { Secp256k1Keypair } = await from('crypto/dist/index.js')
const given = JSON.parse(readFileSync(0, 'utf8'))

const oldAgent = new AtpAgent({ service: given.oldUrl })
const newAgent = new AtpAgent({ service: given.newUrl })
await oldAgent.login({ identifier: given.handle, password: given.password, ...(given.isTakenDown && { allowTakendown: true }), ...(given.signInCode && { authFactorToken: given.signInCode }) })
const did = oldAgent.session?.did

// Create account
const newServerDid = (await newAgent.com.atproto.server.describeServer()).data.did
const serviceJwt = (await oldAgent.com.atproto.server.getServiceAuth({ aud: newServerDid, lxm: 'com.atproto.server.createAccount' })).data.token
await newAgent.com.atproto.server.createAccount(
  { handle: given.newHandle, email: given.newEmail, password: given.newPassword, did, ...(given.inviteCode && { inviteCode: given.inviteCode }) },
  { headers: { authorization: `Bearer ${serviceJwt}` }, encoding: 'application/json' },
)
await newAgent.login({ identifier: given.newHandle, password: given.newPassword })

// Migrate Data
const repo = await oldAgent.com.atproto.sync.getRepo({ did })
await newAgent.com.atproto.repo.importRepo(repo.data, { encoding: 'application/vnd.ipld.car' })
let cursor
do {
  const listed = await oldAgent.com.atproto.sync.listBlobs({ did, cursor })
  for (const cid of listed.data.cids) {
    const blob = await oldAgent.com.atproto.sync.getBlob({ did, cid })
    if (given.like === 'airport') {
      if (!blob.headers['content-length']) throw new Error(`Blob ${cid} has no content length`)
      await newAgent.com.atproto.repo.uploadBlob(blob.data)
    } else {
      await newAgent.com.atproto.repo.uploadBlob(blob.data, { encoding: blob.headers['content-type'] })
    }
  }
  cursor = listed.data.cursor
} while (cursor)
const preferences = await oldAgent.app.bsky.actor.getPreferences()
await newAgent.app.bsky.actor.putPreferences(preferences.data)

// Migrate Identity
const recoveryKey = await Secp256k1Keypair.create({ exportable: true })
await oldAgent.com.atproto.identity.requestPlcOperationSignature()
const recommended = await newAgent.com.atproto.identity.getRecommendedDidCredentials()
const credentials = { ...recommended.data, rotationKeys: [recoveryKey.did(), ...(recommended.data.rotationKeys ?? [])] }
const token = execFileSync(given.code[0], given.code.slice(1)).toString().trim()
const signed = await oldAgent.com.atproto.identity.signPlcOperation({ token, ...credentials })
await newAgent.com.atproto.identity.submitPlcOperation({ operation: signed.data.operation })

// Finalize Migration
await newAgent.com.atproto.server.activateAccount()
await oldAgent.com.atproto.server.deactivateAccount({})
console.log(JSON.stringify({ did, recoveryKey: recoveryKey.did() }))
