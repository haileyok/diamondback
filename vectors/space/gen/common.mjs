// What the generators share. Each writes what the reference's own code says: a built checkout of bluesky-social/atproto, which is only read.
//
//   node set.mjs ATPROTO > ../set.txt        and so on for the others. all.sh runs all of them
//
// Made with 941254a16eff3521541b00235d0fce711bdf7b22 and node 24.22.3. The clock stands still at NOW, and random numbers aren't random,
// so another run writes the same.
import { createHash, webcrypto } from 'node:crypto'
import { createRequire } from 'node:module'
import { mock } from 'node:test'
import { pathToFileURL } from 'node:url'

export const root = process.argv[2]
export const NOW = 1797900005000
mock.timers.enable({ apis: ['Date'], now: NOW })

export const load = (path) => import(pathToFileURL(`${root}/packages/${path}`))
export const require = createRequire(`${root}/packages/space/dist/index.js`)

let counter = 0
// Bytes that look random.
export const some = (n) => {
  let out = Buffer.alloc(0)
  while (out.length < n) out = Buffer.concat([out, createHash('sha256').update(`diamondback space ${process.argv[1].replace(/.*\//, '')} ${counter++}`).digest()])
  return out.subarray(0, n)
}
export const below = (n) => some(4).readUInt32BE() % n
export const pick = (list) => list[below(list.length)]
webcrypto.getRandomValues = (array) => (array.set(some(array.length)), array)

export const hex = (bytes) => (bytes.length ? Buffer.from(bytes).toString('hex') : '-')
export const text = (value) => hex(Buffer.from(value, 'utf8'))
export const line = (...fields) => console.log(fields.join(' '))
// What a call says: its value, or the error's code (or `-`) and message.
export const outcome = async (call) => {
  try {
    return { value: await call() }
  } catch (error) {
    return { code: error.code ?? error.name, message: error.message, error }
  }
}
// The text with a few changes, of which most break it: pieces that mean something in a structured field, characters that go, and parts that move.
const PIECES = [';', '=', ',', ', ', '"', '\\', '(', ')', ' ', '\t', ':', '?1', '?0', '*', '-', '.', '1', '12.5', '-3.25', '0.001', '123456789012345', '1234567890123456', '1234567890123.5', '1.2345', '-0', 'a', 'A', 'tag', ';sf', ';tag="x"', ';alg="hmac-sha256"', ';keyid="did:web:x.test"', ':AAAA:', ':AA=:', 'tok/en', '~', '\\"', '\\\\', '_', 'é', '\u007f', 'mac=("a");tag="other"', 'x=1', ';created=1700000000']
export const damaged = (value) => {
  let it = value
  for (let i = 0; i <= below(3); i++) {
    const at = below(it.length + 1)
    const to = Math.min(it.length, at + 1 + below(below(2) ? 2 : 20))
    const how = below(6)
    if (how < 3) it = it.slice(0, at) + pick(PIECES) + it.slice(at)
    else if (how === 3) it = it.slice(0, at) + it.slice(to)
    else if (how === 4) it = it.slice(0, at) + pick(PIECES) + it.slice(to)
    else it = it.slice(0, at) + it.slice(at, to) + it.slice(at)
  }
  return it
}
