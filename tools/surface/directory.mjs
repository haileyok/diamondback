// The PLC directory's own server (github.com/did-method-plc/did-method-plc) with an empty database in memory, for tests on loopback. It refuses what the real one refuses: a wrong signature or `prev`, an
// If-Match that isn't the last operation, keys and names that it doesn't take, a recovery after 72 hours, and the eleventh operation of a DID within an hour. The database in memory leaves that
// last one out, so it is put back here.
//
//	node directory.mjs CHECKOUT [PORT]     CHECKOUT is did-method-plc, built (pnpm install && pnpm run build). Prints `directory: PORT` once it listens
//
// One thing is only for tests, POST /test/clock with {"forward": MILLISECONDS}: from then on it is so much later for this process.
import { createRequire } from 'node:module'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [, , checkout, port] = process.argv
process.env.LOG_ENABLED ??= 'false'
const from = (path) => import(pathToFileURL(resolve(checkout, path)).href)

let forward = 0
const now = Date.now.bind(Date)
const Real = Date
globalThis.Date = class extends Real {
  constructor(...parts) {
    if (parts.length === 0) super(now() + forward)
    else super(...parts)
  }
  static now() {
    return now() + forward
  }
}

const { PlcServer } = await from('packages/server/dist/index.js')
const { MockDatabase } = await from('packages/server/dist/db/mock.js')
const { enforceOpsRateLimit } = await from('packages/server/dist/constraints.js')
const { assureValidNextOp } = await from('packages/lib/dist/index.js')
const express = createRequire(join(resolve(checkout), 'packages/server/package.json'))('express')

class Database extends MockDatabase {
  // As packages/server/src/db/index.ts does it: an operation that undoes others isn't counted.
  async validateAndAddOp(did, proposed, date, ifMatch) {
    const before = await this.indexedOpsForDid(did)
    const add = () => super.validateAndAddOp(did, proposed, date, ifMatch)
    if (before.length === 0 || proposed.prev === null) return add()
    let undone = []
    try {
      undone = (await assureValidNextOp(did, before, proposed, date)).nullified
    } catch {
      return add()
    }
    if (undone.length === 0) enforceOpsRateLimit(before)
    await add()
  }
}

const app = express()
app.post('/test/clock', express.json(), (request, response) => {
  forward += request.body.forward
  response.json({ now: new Date().toISOString() })
})
app.use(PlcServer.create({ db: new Database() }).app)
const server = app.listen(Number(port ?? 0), '127.0.0.1', () => console.log(`directory: ${server.address().port}`))
// Whoever asks keeps the connection for as long as it likes.
server.keepAliveTimeout = 0
process.on('SIGTERM', () => process.exit(0))
