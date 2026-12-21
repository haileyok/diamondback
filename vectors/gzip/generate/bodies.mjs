// Writes bodies of requests, and what the reference makes of them: node's zlib and then raw-body with a limit, which is
// what @atproto/xrpc-server does. Our decoder has no part in this.
//
//   node bodies.mjs RAW_BODY_FOLDER [SEED COUNT] > ../bodies.txt
//
// RAW_BODY_FOLDER is node_modules/raw-body of a checkout of the reference. With SEED and COUNT it writes so many damaged
// bodies and nothing else, for a longer search. Each line has the encoding, the limit, the body in base64, and then one of
//   = the content in base64
//   # its length and CRC-32, if it is long
//   ! zlib's words, for an answer of 400
//   > for one of 413
// A body arrives in one piece. In pieces, one that is both damaged and too large may get the other of the two answers.
import zlib from 'zlib'
import { Readable } from 'stream'
import { createRequire } from 'module'

const [folder, seed, count] = process.argv.slice(2)
const getBody = createRequire(folder + '/index.js')('./index.js')
const seen = new Set()

const read = (body, encoding, limit) => new Promise(done => {
  const stream = encoding === 'gzip' ? zlib.createGunzip() : zlib.createInflate()
  Readable.from(body.length ? [body] : [], { objectMode: false }).pipe(stream)
  getBody(stream, { limit }, (error, content) => {
    stream.on('error', () => {})
    if (!error) done(content.length > 200 ? `# ${content.length} ${zlib.crc32(content).toString(16).padStart(8, 0)}` : `= ${content.toString('base64')}`)
    else if (error.type === 'entity.too.large') done('>')
    else done(`! ${error.message}`)
  })
})
const add = async (body, encoding = 'gzip', limit = 100000) => {
  const line = `${encoding} ${limit} ${body.toString('base64') || '-'} `
  if (seen.has(line)) return
  seen.add(line)
  console.log(line + await read(body, encoding, limit))
}

let state = BigInt(seed ?? 7)
const random = n => {
  state = (state * 6364136223846793005n + 1442695040888963407n) & 0xffffffffffffffffn
  return Number((state >> 33n) % BigInt(n))
}
const join = (...parts) => Buffer.concat(parts.map(part => Buffer.from(part)))
// Bits, lowest first: [value, count] pairs, and strings of ones and zeros for codes.
const bits = (...parts) => {
  const all = parts.flatMap(part => typeof part === 'string' ? [...part].map(Number) : Array.from({ length: part[1] }, (_, i) => part[0] >> i & 1))
  const bytes = Buffer.alloc(Math.ceil(all.length / 8))
  all.forEach((bit, i) => { bytes[i >> 3] |= bit << (i & 7) })
  return bytes
}
const HEAD = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3]
const zeros = Buffer.alloc(8)

const text = JSON.stringify({ repo: 'did:plc:ewvi7nxzyoun6zhxrhs64oiz', collection: 'app.bsky.feed.post', record: { $type: 'app.bsky.feed.post', text: 'hello, hello. これは 🙂', langs: ['en', 'ja'], createdAt: '2026-12-18T18:00:00.000Z' } })
const noise = n => Buffer.from(Array.from({ length: n }, () => random(256)))
const contents = [
  Buffer.alloc(0), Buffer.from('a'), Buffer.from(text), Buffer.alloc(300, 'abc'), Buffer.alloc(1000, 0), noise(90),
  join(text, noise(20), text, text.slice(5), Buffer.alloc(40, 'x')),
]
const options = [
  {}, { level: 0 }, { level: 1 }, { level: 9 }, { strategy: zlib.constants.Z_FIXED }, { strategy: zlib.constants.Z_HUFFMAN_ONLY },
  { strategy: zlib.constants.Z_RLE }, { windowBits: 9 }, { memLevel: 1 },
]
const pack = (content, encoding, option) => encoding === 'gzip' ? zlib.gzipSync(content, option) : zlib.deflateSync(content, option)

const damage = async times => {
  for (let i = 0; i < times; i++) {
    const encoding = random(2) ? 'gzip' : 'deflate'
    const content = join(contents[random(contents.length)], random(3) ? '' : contents[random(contents.length)])
    const body = Buffer.from(pack(content, encoding, options[random(options.length)]))
    // Most changes are near the start, where the codes are.
    for (let changes = 1 + random(2); changes > 0; changes--) {
      const at = random(3) ? random(Math.min(body.length, 40)) : random(body.length)
      if (random(3)) body[at] ^= 1 << random(8)
      else body[at] = random(256)
    }
    const cut = random(8) ? body.length : random(body.length + 1)
    await add(body.subarray(0, cut), encoding, random(4) ? 100000 : random(2) ? random(1200) : 16384 * random(3) + random(3))
  }
}

if (count) {
  await damage(Number(count))
} else {
  for (const content of contents) {
    for (const encoding of ['gzip', 'deflate']) {
      for (const option of options) await add(pack(content, encoding, option), encoding)
      for (const limit of [0, content.length - 1, content.length, content.length + 1]) if (limit >= 0) await add(pack(content, encoding), encoding, limit)
    }
  }
  const gzip = zlib.gzipSync(text), deflate = zlib.deflateSync(text), raw = zlib.deflateRawSync(text)
  // The input ends anywhere.
  for (let n = 0; n <= gzip.length; n++) await add(gzip.subarray(0, n))
  for (let n = 0; n <= deflate.length; n++) await add(deflate.subarray(0, n), 'deflate')
  // Each bit is wrong once.
  for (let i = 0; i < gzip.length * 8; i++) { const body = Buffer.from(gzip); body[i >> 3] ^= 1 << (i & 7); await add(body) }
  for (let i = 0; i < deflate.length * 8; i++) if (i < 400 || i > deflate.length * 8 - 48) { const body = Buffer.from(deflate); body[i >> 3] ^= 1 << (i & 7); await add(body, 'deflate') }
  // Formats taken for one another.
  await add(raw, 'deflate'); await add(gzip, 'deflate'); await add(deflate); await add(Buffer.from(text)); await add(Buffer.from(text), 'deflate')
  await add(zlib.deflateSync(text, { dictionary: Buffer.from('hello') }), 'deflate')
  await add(zlib.deflateSync(text, { dictionary: Buffer.from('hello') }).subarray(0, 5), 'deflate')
  // Several members, and what else may follow one.
  const other = zlib.gzipSync('{"more":1}'), empty = zlib.gzipSync('')
  for (const more of [other, join(other, other, gzip), empty, join(empty, empty, other), [0], zeros, join(zeros, other), 'garbage', [0x1f], [0x1f, 0x8b], other.subarray(0, 20), [0, 1, 2], join(other, [0], 'x'), join(other, 'x')]) {
    await add(join(gzip, more)); await add(join(deflate, more), 'deflate')
    await add(join(gzip, more), 'gzip', text.length); await add(join(gzip, more), 'gzip', text.length + 5)
  }
  // A match must not reach into the member before.
  await add(join(gzip, HEAD, bits([1, 1], [1, 2], '0000001', '00100', [0, 1]), zeros))
  // Headers.
  const crc = body => { const word = Buffer.alloc(2); word.writeUInt16LE(zlib.crc32(body) & 0xffff); return join(body, word) }
  const headers = {
    extra: [[0x1f, 0x8b, 8, 4, 1, 2, 3, 4, 2, 255], [5, 0], 'extra'], name: [[0x1f, 0x8b, 8, 8, 0, 0, 0, 0, 0, 3], 'name\0'],
    comment: [[0x1f, 0x8b, 8, 16, 0, 0, 0, 0, 0, 3], 'comment\0'], text: [[0x1f, 0x8b, 8, 1, 0, 0, 0, 0, 0, 3]],
    all: [[0x1f, 0x8b, 8, 29, 0, 0, 0, 0, 0, 3], [2, 0], 'ab', 'name\0', '\0'], none: [[0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 3], [0, 0]],
  }
  for (const parts of Object.values(headers)) {
    const head = join(...parts), rest = join(raw, gzip.subarray(-8))
    await add(join(head, rest))
    const checked = Buffer.from(head); checked[3] |= 2
    await add(join(crc(checked), rest)); await add(join(checked, [1, 2], rest))
    for (let n = 9; n <= crc(checked).length; n++) await add(crc(checked).subarray(0, n))
  }
  for (const flag of [32, 64, 128]) await add(join([0x1f, 0x8b, 8, flag], gzip.subarray(4)))
  for (const [cmf, flg] of [[0x79, 0], [0x88, 0], [0x08, 0], [0x78, 0x20], [0x18, 0], [0x77, 0], [0x98, 0x20]]) {
    const head = [cmf, flg + 31 - (cmf * 256 + flg) % 31]
    await add(join(head, deflate.subarray(2)), 'deflate'); await add(Buffer.from(head), 'deflate')
  }
  // Blocks that are wrong, or nearly. ORDER is that in which the lengths of the code length code are sent.
  const ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15]
  const code = lengths => { // each symbol's code as ones and zeros
    const found = {}; let next = 0
    for (let len = 1; len < 16; len++) { for (const [symbol, n] of Object.entries(lengths).sort((a, b) => a[0] - b[0])) if (n === len) found[symbol] = (next++).toString(2).padStart(len, 0); next *= 2 }
    return found
  }
  const dynamic = (near, far, lengths, ...rest) => {
    const sent = Math.max(4, ...ORDER.map((symbol, i) => lengths[symbol] ? i + 1 : 0))
    return [[1, 1], [2, 2], [near - 257, 5], [far - 1, 5], [sent - 4, 4], ...ORDER.slice(0, sent).map(symbol => [lengths[symbol] ?? 0, 3]), ...rest]
  }
  const body = async (...parts) => { for (const end of [zeros, [], [255, 255, 255, 255, 255, 255, 255, 255, 255, 255]]) await add(join(HEAD, bits(...parts), end)) }
  await body([1, 1], [3, 2])
  await body([1, 1], [0, 2], [0, 5], [3, 16], [0xfffd, 16]); await body([1, 1], [0, 2], [0, 5], [3, 16], [0xfffc, 16]); await body([1, 1], [0, 2], [0, 5], [0, 16], [0xffff, 16]); await body([0, 1], [0, 2], [0, 5], [0, 16], [0xffff, 16], [1, 1], [1, 2], '0000000')
  await body([1, 1], [1, 2], '11000110'); await body([1, 1], [1, 2], '11000111') // symbols 286 and 287
  await body([1, 1], [1, 2], '10010001', '0000001', '11110'); await body([1, 1], [1, 2], '10010001', '0000001', '11111') // distances 30 and 31
  await body([1, 1], [1, 2], '10010001', '0000001', '00000', '0000000'); await body([1, 1], [1, 2], '10010001', '0000001', '00001', '0000000')
  await body(...dynamic(287, 1, {})); await body(...dynamic(288, 1, {})); await body(...dynamic(257, 31, {})); await body(...dynamic(257, 32, {})); await body(...dynamic(286, 30, {}))
  await body(...dynamic(257, 1, { 0: 1 })); await body(...dynamic(257, 1, { 0: 2, 1: 1 })); await body(...dynamic(257, 1, { 0: 1, 1: 1, 2: 1 })); await body(...dynamic(257, 1, { 0: 1, 16: 1 }, '1', [0, 2]))
  const c = code({ 0: 2, 1: 2, 2: 2, 18: 2 }), lengths = { 0: 2, 1: 2, 2: 2, 18: 2 }
  const run = n => [c[18], [n - 11, 7]] // n zeros
  const upto = (...list) => { // lengths of the symbols given as [symbol, length], with zeros between
    const parts = []; let at = 0
    for (const [symbol, n] of list) { let gap = symbol - at; while (gap >= 11) { const k = Math.min(gap, 138); parts.push(...run(k)); gap -= k } while (gap-- > 0) parts.push(c[0]); if (n !== undefined) { parts.push(c[n]); at = symbol + 1 } else at = symbol }
    return parts
  }
  await body(...dynamic(257, 1, lengths, ...upto([97, 1], [256, 1], [257, 0]), '0', '0', '1')) // no distances
  await body(...dynamic(257, 1, lengths, ...upto([97, 1], [257, 1]))) // no end
  await body(...dynamic(257, 1, lengths, ...upto([256, 1], [257, 0]), '0')); await body(...dynamic(257, 1, lengths, ...upto([256, 1], [257, 0]), '1')) // only the end
  await body(...dynamic(257, 1, lengths, ...upto([256, 2], [257, 1]))); await body(...dynamic(257, 1, lengths, ...upto([97, 1], [98, 1], [256, 1], [257, 1])))
  for (const far of [0, 1, 2]) await body(...dynamic(258, 1, lengths, ...upto([97, 2], [98, 2], [256, 2], [257, 2], [258, far]), '00', '00', '00', '11', '0', '10'))
  await body(...dynamic(258, 1, lengths, ...upto([97, 2], [98, 2], [256, 2], [257, 2], [258, 1]), '00', '11', '1', '10'))
  await body(...dynamic(258, 2, lengths, ...upto([97, 2], [98, 2], [256, 2], [257, 2], [258, 1], [259, 1]), '00', '11', '0', '11', '1', '10'))
  await body(...dynamic(258, 2, lengths, ...upto([97, 2], [98, 2], [256, 2], [257, 2], [258, 1], [259, 2]))); await body(...dynamic(258, 3, lengths, ...upto([97, 2], [98, 2], [256, 2], [257, 2], [258, 1], [259, 1], [260, 1])))
  await body(...dynamic(257, 1, lengths, ...run(138), ...run(120))); await body(...dynamic(257, 1, lengths, ...run(138), ...run(121))); await body(...dynamic(257, 1, lengths, ...run(138), ...run(119), c[1]))
  const d = code({ 0: 1, 16: 1 }); await body(...dynamic(257, 1, { 0: 1, 16: 1 }, d[16], [0, 2])); await body(...dynamic(257, 1, { 0: 1, 16: 1 }, d[0], ...Array(43).fill([d[16], [3, 2]]).flat())); await body(...dynamic(257, 1, { 0: 1, 16: 1 }, d[0], ...Array(42).fill([d[16], [3, 2]]).flat(), d[16], [2, 2]))
  // Around the limit. The content is long, and node hands it on in parts of 16384.
  for (const length of [16383, 16384, 16385, 32768, 49152]) {
    for (const option of [{}, { strategy: zlib.constants.Z_HUFFMAN_ONLY, level: 1 }]) {
      const long = zlib.gzipSync(Buffer.alloc(length, 'abcdefgh'), option), wrong = Buffer.from(long)
      wrong[long.length - 8] ^= 1
      const bodies = option.level ? [wrong] : [long, wrong, long.subarray(0, -8), long.subarray(0, -1), long.subarray(0, -10), join(long, 'x'), join(long, other)]
      if (option.level && length > 16385) continue
      for (const some of bodies) for (const limit of [16382, 16383, 16384, 32767, 32768, 49151, 49152]) if (Math.abs(limit - length) < 20000) await add(some, 'gzip', limit)
    }
  }
  // The output fills a part to its end, and then something is wrong or comes to an end.
  const full = zlib.deflateRawSync(Buffer.alloc(16384, 'abcdefgh'), { finishFlush: zlib.constants.Z_SYNC_FLUSH })
  for (const limit of [16383, 16384, 100]) {
    for (const parts of [[[1, 1], [3, 2]], [[1, 1], [1, 2], '11000110'], [[1, 1], [1, 2], '0000001', '11110'], [[1, 1], [1, 2], '0000001', '11101', [8191, 13]], [[1, 1], [1, 2], '0000000'], [[1, 1], [1, 2], '10010001', '0000000'], [[1, 1], [0, 2], [0, 5], [1, 16], [0xfffe, 16], [65, 8]], [[1, 1], [0, 2], [0, 5], [1, 16], [0xffff, 16]]]) {
      for (const end of [zeros, []]) { await add(join(HEAD, full, bits(...parts), end), 'gzip', limit); await add(join([0x78, 0x9c], full, bits(...parts), end), 'deflate', limit) }
    }
  }
  // Bombs.
  for (const limit of [1000, 1000000, 9999999, 10000000]) { await add(zlib.gzipSync(Buffer.alloc(10000000)), 'gzip', limit); await add(zlib.deflateSync(Buffer.alloc(10000000)), 'deflate', limit) }
  await damage(1500)
}
