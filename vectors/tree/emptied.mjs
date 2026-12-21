// Commits that replace the only record of a repository: node emptied.mjs FOLDER > emptied.json, with FOLDER as for ref.mjs.
//
// Each has the layers of the old key and the new one, whether the new key comes first in the tree, and the batch. `root` is that of a new tree with only the
// new record: a repository's root says what is in it, and not what was there before.
import { createRequire } from 'node:module'
import { pathToFileURL } from 'node:url'

const load = async (name) => import(pathToFileURL(createRequire(process.argv[2] + '/x.js').resolve(name)))
const { MemoryBlockstore, MST } = await load('@atproto/repo')
const { sha256 } = await load('@atproto/crypto')
const { encode } = await load('@atproto/lex-cbor')
const { cidForCbor } = await load('@atproto/lex-data')

const layer = async (key) => Math.clz32(Buffer.from(await sha256(key)).readUInt32BE()) >> 1

const keyAt = async (at, start) => {
  for (let i = 0; ; i++) {
    const key = `com.example.note/${start}${i}`
    if ((await layer(key)) === at) return key
  }
}

const other = 'com.example.note/other'
const cases = []
for (const [oldLayer, newLayer] of [[0, 3], [3, 0], [2, 2]]) {
  for (const newIsFirst of [true, false]) {
    for (const order of ['delete, create', 'create, delete', 'create and delete another, delete, create']) {
      const [before, after] = [await keyAt(oldLayer, 'm'), await keyAt(newLayer, newIsFirst ? 'a' : 'z')]
      const writes = [['delete', before, null], ['create', after, 2]]
      if (order.startsWith('create, ')) writes.reverse()
      if (order.includes('another')) writes.unshift(['create', other, 3], ['delete', other, null])
      const fresh = await (await MST.create(new MemoryBlockstore())).add(after, await cidForCbor(encode({ n: 2 })))
      cases.push({ layers: [oldLayer, newLayer], newIsFirst, before: [before, 1], writes, root: (await fresh.getPointer()).toString() })
    }
  }
}
console.log(`[\n${cases.map((c) => '  ' + JSON.stringify(c)).join(',\n')}\n]`)
