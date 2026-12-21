// Records whose JSON is easy to get wrong, with what the CBOR of each stands for.
//
//   node json-gaps.mjs REFERENCE_DIR OUT_DIR
//
// It writes json-gaps.tsv, with a name and then the JSON that a client writes, the CBOR that the reference stores, its CID,
// "ok" and the JSON that the reference makes of that CBOR, or "no" and the message, and the JSON that a reader of the CBOR has to get. The
// last is JSON.stringify of what the client wrote, with U+FFFD for each half of a surrogate pair, since CBOR has none. All but the name, the CID
// and "ok" are in hexadecimal.
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [reference, out] = [process.argv[2], process.argv[3]]
const load = (path) => import(pathToFileURL(join(reference, path)).href)
const { jsonToLex, lexStringify } = await load('packages/lex/lex-json/dist/index.js')
const { cidForLex, encode, decode } = await load('packages/lex/lex-cbor/dist/index.js')
const hex = (bytes) => Buffer.from(bytes).toString('hex')

const sources = {
  'mark at the start of a text': '{"text":"\ufeffhello"}',
  'mark alone': '{"text":"\ufeff"}',
  'two marks': '{"text":"\ufeff\ufeffhello"}',
  'mark at the start of a long text': `{"text":"\ufeff${'x'.repeat(200)}"}`,
  'mark inside a text': '{"text":"hello\ufeff"}',
  'mark at the start of a key': '{"\ufeffa":1}',
  'mark that makes two keys the same': '{"\ufeffa":1,"a":2}',
  'half of a pair': '{"text":"a\\ud83d"}',
  'half of a pair in a key': '{"\\ud83d":1}',
  'keys that are the same without halves': '{"\\ud83d":1,"\\ufffd":2}',
  'integer-like keys in objects and arrays': '{"b":{"9":1,"a":[{"10":1,"z":0,"9":1}],"10":2},"1":0}',
  'keys that are no array indices': '{"4294967295":1,"01":1,"4294967294":1,"-1":1,"0":1}',
}
const lines = await Promise.all(Object.entries(sources).map(async ([name, source]) => {
  const record = jsonToLex(JSON.parse(source), { strict: true })
  const bytes = encode(record)
  let answer
  try {
    answer = ['ok', lexStringify(decode(bytes), { strict: false })]
  } catch (error) {
    answer = ['no', error.message]
  }
  // Through CBOR's order of keys, as a record that is read has it
  const ordered = (it) => Array.isArray(it) ? it.map(ordered) : it && typeof it === 'object'
    ? Object.fromEntries(Object.entries(it).map(([key, value]) => [key.toWellFormed(), ordered(value)])
        .sort(([one], [other]) => Buffer.byteLength(one) - Buffer.byteLength(other) || Buffer.compare(Buffer.from(one), Buffer.from(other))))
    : typeof it === 'string' ? it.toWellFormed() : it
  return [name, hex(source), hex(bytes), String(await cidForLex(record)), answer[0], hex(answer[1]), hex(JSON.stringify(ordered(JSON.parse(source))))].join('\t')
}))
writeFileSync(join(out, 'json-gaps.tsv'), lines.join('\n') + '\n')
