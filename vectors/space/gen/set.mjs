// Set hashes and commits.
//
//   output LENGTH STATE             the state after adding the first LENGTH of the bytes 0 to 250, again and again, to the empty set
//   set DIGEST EMPTY +ELEMENT..     what LtHash says after these steps. `+` adds an element, `-` removes one. EMPTY: 1 if it is the empty set's hash
//   state LENGTH VERDICT            whether a state of so many bytes is taken
//   element PATH CID ELEMENT        what a record is in the set
//   commit REPO SPACE REV DATA JSON PATH CID..       the commit of a repo with these records, as an answer has it
//   ops DIGEST PATH OLD NEW..       applyOps: `-` for no CID
import { NOW, below, hex, line, load, pick, require, some, text } from './common.mjs'

const { LtHash, RepoCommit } = await load('space/dist/index.js')
const { formatSetHashElement } = await load('space/dist/util.js')
const { cidForCbor, lexToJson } = await load('lex/lex-data/dist/index.js').then(async (it) => ({ ...it, ...(await load('lex/lex-json/dist/index.js')) }))
const { TID } = await load('common/dist/index.js')
const { blake3 } = require('@noble/hashes/blake3')

// ---- BLAKE3 itself, also of what is longer than one of its chunks. LtHash only takes texts, so its first step is done here
const pattern = (n) => Uint8Array.from({ length: n }, (_, i) => i % 251)
for (const n of [0, 1, 2, 3, 63, 64, 65, 127, 128, 129, 1023, 1024, 1025, 2047, 2048, 2049, 3072, 3073, 4096, 4097, 5120, 5121, 6144, 7168, 8193, 16384, 31744, 102400])
  line('output', n, hex(blake3(pattern(n), { dkLen: 2048 })))

// ---- Sets
const words = ['app.bsky.feed.post/3jui7kd54zh2y', '', 'a', 'é', 'app.bsky.group.message/self', 'x'.repeat(1024), 'y'.repeat(1025), 'x'.repeat(5000)]
const say = (steps) => {
  const set = new LtHash()
  for (const [sign, element] of steps) sign === '+' ? set.add(element) : set.remove(element)
  line('set', hex(set.digest()), set.isEmpty() ? 1 : 0, ...steps.map(([sign, element]) => sign + text(element)))
}
say([])
for (const word of words) say([['+', word]]), say([['-', word]]), say([['+', word], ['-', word]]), say([['+', word], ['+', word]])
for (let i = 0; i < 60; i++) {
  const all = Array.from({ length: 1 + below(12) }, () => some(1 + below(40)).toString('base64'))
  const steps = all.map((it) => ['+', it])
  say(steps)
  say(steps.toSorted(([, a], [, b]) => (a < b ? -1 : 1)))
  // Some go again, or some that never were there.
  const gone = all.filter(() => below(2))
  say([...steps, ...gone.map((it) => ['-', it])])
  say(all.filter((it) => !gone.includes(it)).map((it) => ['+', it]))
  say([...gone.map((it) => ['-', it]), ...steps])
}
for (const n of [0, 1, 32, 2046, 2047, 2048, 2049, 4096]) {
  let verdict = 'ok'
  try {
    new LtHash(some(n))
  } catch {
    verdict = 'refused'
  }
  line('state', n, verdict)
}

// ---- Records and commits
const cids = await Promise.all(Array.from({ length: 40 }, () => cidForCbor(some(1 + below(99)))))
const paths = ['app.bsky.feed.post/3jui7kd54zh2y', 'app.bsky.feed.post/self', 'com.example.a/b', 'com.example.a/~.:-_', 'com.atproto.memberspace.member/did:plc:ewvi7nxzyoun6zhxrhs64oiz', `com.example.long/${'k'.repeat(512)}`]
for (const path of paths) for (const cid of cids.slice(0, 3)) line('element', text(path), cid, text(formatSetHashElement(...path.split('/'), cid)))
const repo = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const space = 'at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default'
for (const count of [0, 1, 2, 3, 6]) {
  const records = paths.slice(0, count).map((path) => ({ path, cid: pick(cids) }))
  const commit = RepoCommit.fromRecords(records.map(({ path, cid }) => ({ collection: path.split('/')[0], rkey: path.split('/')[1], cid }))).toCommit({
    repo,
    space,
    rev: TID.fromTime(NOW * 1000 + count, 7).toString(),
  })
  line('commit', repo, space, commit.rev, hex(commit.data), text(JSON.stringify(lexToJson(commit))), ...records.flatMap(({ path, cid }) => [text(path), cid]))
}
for (let i = 0; i < 40; i++) {
  const ops = Array.from({ length: 1 + below(9) }, () => {
    const [collection, rkey] = pick(paths).split('/')
    return { collection, rkey, prev: below(3) ? pick(cids) : null, cid: below(3) ? pick(cids) : null }
  })
  const hash = new RepoCommit().applyOps(ops).setHash.digest()
  line('ops', hex(hash), ...ops.flatMap((op) => [text(`${op.collection}/${op.rkey}`), op.prev ?? '-', op.cid ?? '-']))
}
