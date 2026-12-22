// STAR archives. Every field is hex, or `-` if it is empty, but for numbers and words.
//
//   write ARCHIVE META KEY VALUE..                        writeStar
//   star LIMITS ARCHIVE PAIRS MESSAGE                     readStar with these limits (META,KEY,VALUE), or `none`: how many pairs it gives and then the error's message, or `ok`
//   write-repo ARCHIVE REPO SPACE REV DATA PATH VALUE..   writeRepoStar
//   repo ARCHIVE RECORDS SUM MESSAGE STRICTER             readRepoStar: how many records it gives, SHA-256 of `PATH CID\n` of each, and `ok`, the error's message, or `other` for any
//                                                         other exception. STRICTER: `cbor` if a record isn't in canonical CBOR or has an integer that 64 bits with a sign don't hold, `utf8` if a key isn't UTF-8, or `-`
//   write-meta ARCHIVE SPACE POLICY N KEY VALUE.. DID REV DATA SPACEREV..      writeSpaceMetaStar. N pairs of the policy's state, whose values are CBOR, and then the writers
//   meta ARCHIVE SUM MESSAGE STRICTER                     readSpaceMetaStar: SHA-256 of a line for each part, as the test has them
import { createHash } from 'node:crypto'
import { isUtf8 } from 'node:buffer'
import { readFileSync } from 'node:fs'
import { NOW, below, hex, line, load, outcome, pick, root, some, text } from './common.mjs'

const space = await load('space/dist/index.js')
const { readStar, writeStar } = await load('star/dist/index.js')
const { decode, encode } = await load('lex/lex-cbor/dist/index.js')
const { cidForCbor } = await load('lex/lex-data/dist/index.js')
const { TID } = await load('common/dist/index.js')

const collect = async (parts) => {
  const all = []
  for await (const part of parts) all.push(part)
  return Buffer.concat(all)
}
const known = ['StarParseError', 'SpaceRepoVerificationError', 'SpaceMetaArchiveError']
const verdict = ({ code, message, error }) => (code === undefined ? 'ok' : known.includes(error.name) ? text(message) : 'other')
const bytes = (value) => Buffer.from(value, 'utf8')
const sum = (parts) => createHash('sha256').update(parts.join('')).digest('hex')
const varint = (n) => {
  const out = []
  while (n >= 128) out.push((n % 128) | 128), (n = Math.floor(n / 128))
  return Buffer.from([...out, n])
}
const sized = (it) => Buffer.concat([varint(it.length), it])
const pair = (key, value) => Buffer.concat([Buffer.from([1]), sized(bytes(key)), sized(value)])
const MAGIC = Buffer.from([0x2a, 0x6c, 1, 0])
const archive = (meta, pairs, end = Buffer.from([0])) => Buffer.concat([MAGIC, sized(Buffer.isBuffer(meta) ? meta : encode(meta)), ...pairs.map(([key, value]) => pair(key, Buffer.isBuffer(value) ? value : encode(value))), end])
const changed = (it) => {
  let out = Buffer.from(it)
  for (let i = 0; i <= below(2); i++) {
    const at = below(out.length + 1)
    const how = below(5)
    if (how === 0 && at < out.length) out[at] ^= 1 << below(8)
    else if (how === 1 && at < out.length) out[at] = below(256)
    else if (how === 2) out = Buffer.concat([out.subarray(0, at), some(1 + below(3)), out.subarray(at)])
    else if (how === 3) out = Buffer.concat([out.subarray(0, at), out.subarray(at + 1 + below(3))])
    else out = out.subarray(0, at)
  }
  return out
}

// ---- The format
const fixtures = (name) => JSON.parse(readFileSync(`${root}/packages/star/tests/interop/${name}-star-fixtures.json`))
const star = async (bytes, limits) => {
  const [maxMetaLength, maxKeyLength, maxValueLength] = limits ?? []
  let pairs = 0
  const said = await outcome(async () => {
    await using reader = await readStar([bytes], limits ? { maxMetaLength, maxKeyLength, maxValueLength } : {})
    for await (const _ of reader.pairs) pairs++
  })
  line('star', limits?.join(',') ?? 'none', hex(bytes), pairs, verdict(said))
}
const good = []
for (const { star_hex, decoded } of fixtures('valid')) {
  const file = Buffer.from(star_hex, 'hex')
  const pairs = decoded.pairs.flatMap(({ key_hex, value_hex }) => [key_hex || '-', value_hex || '-'].map((it) => it.toLowerCase()))
  line('write', hex(file), hex(encode((await readStar([file])).meta)), ...pairs)
  await star(file)
  good.push(file)
}
for (const { star_hex } of fixtures('invalid')) await star(Buffer.from(star_hex, 'hex'))
for (let i = 0; i < 20; i++) {
  const meta = { $type: pick(['a', 'org.example.type', '']), ...(below(2) ? { more: below(1000), list: [1, 'x', null, some(3)] } : {}) }
  const pairs = Array.from({ length: below(6) }, () => ({ key: some(below(200)), value: some(below(400)) }))
  const file = await collect(writeStar(meta, pairs))
  line('write', hex(file), hex(encode(meta)), ...pairs.flatMap(({ key, value }) => [hex(key), hex(value)]))
  await star(file)
  good.push(file)
}
const small = archive({ $type: 'x' }, [['key', { a: 1 }], ['other key', { b: 'x'.repeat(200) }]])
for (const limits of [[9, 9, 205], [8, 9, 205], [9, 8, 205], [9, 9, 204], [9, 2, 0], [0, 0, 0], [1000, 1000, 1000]]) await star(small, limits)
for (const size of [[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f], [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 1], Array(10).fill(0x80).concat(1), Array(20).fill(0xff), Array(12).fill(0x80), [0x80, 0x80, 0x80, 0x80, 0x10], [0x80, 0], [0x81, 0x80, 0], [0x80], [0xff, 0xff, 0xff, 0xff, 0x7f]]) {
  await star(Buffer.concat([MAGIC, Buffer.from(size)]), [65536, 4096, 1048576])
  await star(Buffer.concat([small.subarray(0, -1), Buffer.from([1, ...size, 0])]), [65536, 4096, 1048576])
  await star(Buffer.concat([small.subarray(0, -1), Buffer.from([1, 0, ...size, 0])]), [65536, 4096, 1048576])
}
for (let i = 0; i < 1500; i++) await star(changed(pick([small, ...good])), [65536, 4096, 1048576])

// ---- A repo
const repo = 'did:plc:ewvi7nxzyoun6zhxrhs64oiz'
const where = 'at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default'
const rev = (i) => TID.fromTime((NOW + i) * 1000, i % 1024).toString()
const is_huge = (it) => (typeof it === 'bigint' ? it >= 2n ** 63n || it < -(2n ** 63n) : it !== null && typeof it === 'object' && !(it instanceof Uint8Array) && Object.values(it).some(is_huge))
const canonical = (value) => {
  try {
    const it = decode(value)
    return !is_huge(it) && Buffer.compare(Buffer.from(encode(it)), value) === 0
  } catch {
    return false
  }
}
// Which of our own rules refuses an archive, as far as it can be read.
const stricter = async (file) => {
  let rule = '-'
  await outcome(async () => {
    await using reader = await readStar([file])
    for await (const { key, value } of reader.pairs) {
      if (!isUtf8(key)) rule = 'utf8'
      if (!canonical(Buffer.from(value))) rule = 'cbor'
    }
  })
  return rule
}
const read_repo = async (file) => {
  const parts = []
  const said = await outcome(async () => {
    const it = await space.readRepoStar([file])
    for await (const { collection, rkey, cid } of it.records) parts.push(`${collection}/${rkey} ${cid}\n`)
  })
  line('repo', hex(file), parts.length, sum(parts), verdict(said), await stricter(file))
}
const rkeys = ['self', '3jui7kd54zh2y', '3jui7kd54zh2z', 'a', 'B', '~', '.a', '_', ':x']
const collections = ['app.bsky.feed.post', 'app.bsky.feed.postgate', 'com.example.a', 'app.bsky.feed-x.post']
const value_of = () => pick([{}, { $type: 'app.bsky.feed.post', text: some(5).toString('hex'), createdAt: '2026-12-22T00:00:00.000Z' }, { a: [1, -5, null, true, { b: some(4) }], z: 2 ** 40 }, { longer: 'é', c: [[[[]]]] }])
const made = []
for (let i = 0; i < 40; i++) {
  const paths = [...new Set(Array.from({ length: below(12) }, () => `${pick(collections)}/${pick(rkeys)}`))].sort((a, b) => Buffer.compare(bytes(a), bytes(b)))
  const records = []
  for (const path of paths) records.push(await space.serializeRecord(...path.split('/'), value_of()))
  const commit = space.RepoCommit.fromRecords(records).toCommit({ space: where, repo, rev: rev(i) })
  const file = await collect(space.writeRepoStar(commit, records))
  line('write-repo', hex(file), repo, where, commit.rev, hex(commit.data), ...records.flatMap((it) => [text(`${it.collection}/${it.rkey}`), hex(it.bytes)]))
  await read_repo(file)
  made.push({ file, commit, records })
}
const full = made.find(({ records }) => records.length > 4)
const { commit } = full
const meta = { $type: 'atproto-space-repo', ...commit }
const list = full.records.map((it) => [`${it.collection}/${it.rkey}`, Buffer.from(it.bytes)])
// A commit that fits these pairs, so that only what is wrong besides shows
const fits = async (pairs, more = {}) => {
  const set = new space.LtHash()
  for (const [path, value] of pairs) set.add(`${path}/${await cidForCbor(Buffer.isBuffer(value) ? value : encode(value))}`)
  return archive({ ...meta, data: set.digest(), ...more }, pairs)
}
for (const file of [
  archive(meta, list), archive(meta, list.slice(1)), archive(meta, list.slice(0, -1)), archive(meta, []), archive(meta, [...list, list.at(-1)]), archive(meta, list.toReversed()), archive(meta, [list[1], list[0], ...list.slice(2)]),
  archive(meta, [[list[0][0], { other: 1 }], ...list.slice(1)]), archive(meta, [[`${list[0][0]}x`, list[0][1]], ...list.slice(1)]), archive(meta, list, Buffer.alloc(0)), archive(meta, list, Buffer.from([0, 0])), archive(meta, list, Buffer.from([2])),
  archive({ ...meta, ver: 2 }, list), archive({ ...meta, ver: 0 }, list), archive({ ...meta, ver: '1' }, list), archive({ ...meta, $type: 'atproto-space-meta' }, list), archive({ ...meta, repo: 'alice.test' }, list), archive({ ...meta, repo: 1 }, list), archive({ ...meta, space: 'at://did:web:x.test/com.example.a/b' }, list),
  archive({ ...meta, space: `${where}/${repo}/com.example.a/b` }, list), archive({ ...meta, rev: '3jui' }, list), archive({ ...meta, rev: 1 }, list), archive({ ...meta, data: 'x' }, list), archive({ ...meta, data: commit.data.subarray(1) }, list), archive({ ...meta, data: new Uint8Array(0) }, []), archive({ ...meta, more: { a: 1 } }, list),
  ...['ver', 'repo', 'space', 'rev', 'data', '$type'].map((name) => archive(Object.fromEntries(Object.entries(meta).filter(([key]) => key !== name)), list)),
  ...(await Promise.all(
    ['', '/', 'a', 'a/b', 'com.example.a', 'com.example.a/', '/b', 'com.example.a/b/c', 'com.example.a//b', 'com.example.a/a b', 'com.example.a/.', 'com.example.a/..', 'com.example.a/é', `com.example.a/${'k'.repeat(512)}`, `com.example.a/${'k'.repeat(513)}`, 'com.example-/a', 'Com.example.a/a', 'com.example.a/a\n', 'com.example.a#x/a'].map((path) => fits([[path, { a: 1 }]])),
  )),
  ...(await Promise.all(
    [Buffer.from([0xa0]), Buffer.from([0x80]), Buffer.from([0x01]), Buffer.from([]), Buffer.from([0xa1]), Buffer.from([0xa0, 0]), Buffer.from('a1616101', 'hex'), Buffer.from('a161611801', 'hex'), Buffer.from('a2616201616101', 'hex'), Buffer.from('a2616101616102', 'hex'), Buffer.from('a10101', 'hex'), Buffer.from('bf616101ff', 'hex'), Buffer.from('a16161fb3ff8000000000000', 'hex'),
      Buffer.from('a16161fb7ff8000000000000', 'hex'), Buffer.from('a16161f7', 'hex'), Buffer.from('a16161c101', 'hex'), Buffer.from('a1616162', 'hex'), Buffer.from('a1616161ff', 'hex'), Buffer.from(`a16161d82a5825${'00'}01711220${'11'.repeat(32)}`, 'hex'), Buffer.from(`a16161d82a5824${'01711220'}${'11'.repeat(32)}`, 'hex'), Buffer.from('a16161d82a4100', 'hex'),
      Buffer.from('a161611bffffffffffffffff', 'hex'), Buffer.from('a161613bffffffffffffffff', 'hex'), Buffer.from(`a16161${'81'.repeat(200)}80`, 'hex')].map((value) => fits([['com.example.a/b', Buffer.from(value)]])),
  )),
])
  await read_repo(file)
for (let i = 0; i < 700; i++) await read_repo(changed(pick(made).file))

// ---- A space
const read_meta = async (file) => {
  const said = await outcome(() => space.readSpaceMetaStar([file]))
  const it = said.value
  const rule = await stricter(file)
  // What isn't canonical can't always be written again, and then ours refuses it anyway.
  const lines = it && rule === '-' ? [`space ${it.space}\n`, `policy ${hex(encode(it.policy))}\n`, ...it.policyState.map(({ key, value }) => `state ${key} ${hex(encode(value))}\n`), ...it.writers.map(({ did, repoRev, data, spaceRev }) => `writer ${did} ${repoRev} ${hex(data)} ${spaceRev}\n`)] : []
  line('meta', hex(file), sum(lines), verdict(said), rule)
}
const policy = { $type: 'com.atproto.memberspace.policy', publicRead: false, publicWrite: false, allowedApps: ['https://app.example.com/client-metadata.json'] }
const member = { $type: 'com.atproto.memberspace.member', read: true, write: false }
const writer = (i) => ({ repoRev: rev(i), data: some(32), spaceRev: rev(i + 100) })
const spaces = []
for (let i = 0; i < 20; i++) {
  const dids = [...new Set(Array.from({ length: below(8) }, () => pick(['did:web:a.test', 'did:web:b.test', 'did:web:a.testx', 'did:plc:ewvi7nxzyoun6zhxrhs64oiz', 'did:web:B.test', 'did:web:a%2etest'])))]
  const it = {
    space: where,
    policy: pick([policy, { $type: 'com.atproto.personalspace.policy' }]),
    policyState: dids.filter(() => below(3)).map((did) => ({ key: `com.atproto.memberspace.member/${did}`, value: member })),
    writers: dids.filter(() => below(3)).map((did, i) => ({ did, ...writer(i) })),
  }
  const file = await collect(space.writeSpaceMetaStar(it))
  const order = (key) => (a, b) => Buffer.compare(bytes(key(a)), bytes(key(b)))
  const [state, writers] = [it.policyState.toSorted(order((it) => it.key)), it.writers.toSorted(order((it) => it.did))]
  line('write-meta', hex(file), where, hex(encode(it.policy)), state.length, ...state.flatMap(({ key, value }) => [text(key), hex(encode(value))]), ...writers.flatMap(({ did, repoRev, data, spaceRev }) => [did, repoRev, hex(data), spaceRev]))
  await read_meta(file)
  spaces.push(file)
}
const head = { $type: 'atproto-space-meta', ver: 1, space: where }
const [p, a, b, wa, wb] = [['policy', policy], ['com.example.member/a', member], ['com.example.member/b', member], ['writer/did:web:a.test', writer(1)], ['writer/did:web:b.test', writer(2)]]
for (const [meta, pairs] of [
  [head, [p]], [head, [p, a, b, wa, wb]], [head, [p, wa, wb]], [head, [p, a, b]], [head, []], [head, [a]], [head, [wa]], [head, [a, p]], [head, [wa, p]], [head, [p, wa, a]], [head, [p, p]], [head, [p, a, a]], [head, [p, b, a]], [head, [p, wa, wa]], [head, [p, wb, wa]], [head, [p, a, p]],
  [{ ...head, $type: 'atproto-space-repo' }, [p]], [{ ...head, ver: 2 }, [p]], [{ ...head, ver: '1' }, [p]], [{ ...head, space: repo }, [p]], [{ ...head, more: 1 }, [p]], [{ $type: head.$type, space: where }, [p]], [{ $type: head.$type, ver: 1 }, [p]],
  ...['writer/', 'writer/bob', 'writer/did:web:a.test/x', 'writer', 'Writer/did:web:a.test', 'policyx', 'polic', '', 'x', 'é'].map((key) => [head, [p, [key, writer(3)]]]),
  ...[{ repoRev: undefined }, { data: undefined }, { spaceRev: undefined }, { repoRev: 'x' }, { data: 'x' }, { spaceRev: 1 }, { more: 1, did: 'x' }, { data: new Uint8Array(0) }, { data: some(100) }].map((change) => [head, [p, ['writer/did:web:c.test', Object.fromEntries(Object.entries({ ...writer(4), ...change }).filter(([, value]) => value !== undefined))]]]),
  ...['80', '01', '', 'a1', 'a000', 'a2616201616101', 'a16161fb3ff8000000000000'].flatMap((value) => [[head, [['policy', Buffer.from(value, 'hex')]]], [head, [p, ['com.example.member/a', Buffer.from(value, 'hex')]]], [head, [p, ['writer/did:web:a.test', Buffer.from(value, 'hex')]]]]),
  [head, [p, ['com.example.member/' + 'x'.repeat(4096 - 19), member]]], [head, [p, ['com.example.member/' + 'x'.repeat(4097 - 19), member]]],
])
  await read_meta(archive(meta, pairs))
await read_meta(Buffer.concat([archive(head, [p], Buffer.alloc(0)), Buffer.from([1]), sized(Buffer.from([0xff, 0xfe])), sized(encode(member)), Buffer.from([0])]))
for (let i = 0; i < 500; i++) await read_meta(changed(pick(spaces)))
