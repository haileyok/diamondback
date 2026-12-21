// The same steps as ours.rs, by the reference's own functions and as its server calls them.
//
//   node theirs.mjs REFERENCE_DIR INPUTS
//
// The time is the whole process's, so its garbage collector is in it. JavaScript doesn't say what it allocates.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [reference, inputs] = process.argv.slice(2)
const load = (path) => import(pathToFileURL(join(reference, path)).href)
const { jsonToLex, lexStringify } = await load('packages/lex/lex-json/dist/index.js')
const { encode } = await load('packages/lex/lex-cbor/dist/index.js')
const { getMain } = await load('packages/lex/lex-schema/dist/index.js')
const { cborToLexRecord } = await load('packages/repo/dist/index.js')
const { validateRecord } = await load('packages/pds/dist/repo/prepare.js')
const { recordWriteInputOptions } = await load('packages/pds/dist/api/record-input.js')
const { com } = await load('packages/pds/dist/lexicons/index.js')

const ROUNDS = 41
const ROUND = 8_000
const WARM = 400_000

let kept
const now = () => {
  const { user, system } = process.cpuUsage()
  return user + system
}
const time = (path, input, step, size, work) => {
  // Until the compiler has done what it does
  const start = now()
  let times = 0
  while (now() - start < WARM || times < 2000) {
    kept = work()
    times++
    if (now() - start > 4 * WARM) break
  }
  times = Math.max(1, Math.round((times * ROUND) / (now() - start)))
  const taken = []
  for (let round = 0; round < ROUNDS; round++) {
    const start = now()
    for (let i = 0; i < times; i++) kept = work()
    taken.push(((now() - start) * 1000) / times)
  }
  taken.sort((a, b) => a - b)
  const at = (part) => taken[((ROUNDS - 1) * part) / 4].toFixed(0)
  console.log(['theirs', path, input, step, at(2), at(1), at(3), '', '', size].join('\t'))
}

const options = Object.freeze(recordWriteInputOptions(1))
const schema = getMain(com.atproto.repo.createRecord).input.schema
const create = (body) => {
  const { collection, rkey = '3l6oveex3ii2l', record } = schema.parse(jsonToLex(JSON.parse(body.toString('utf8')), options), options)
  const bytes = encode(record)
  validateRecord(record, rkey, { validationPath: ['record'] })
  return bytes
}

const names = ['short', 'rich', 'like', 'follow', 'profile', 'longest', 'refused']
for (const name of names) {
  const body = readFileSync(join(inputs, `${name}.json`))
  const step = (step, work) => time('createRecord', name, step, body.length, work)
  const isRefused = name === 'refused'
  const refusal = (work) => {
    if (!isRefused) return work
    return () => {
      try {
        work()
      } catch (error) {
        return error.message
      }
      throw new Error('not refused')
    }
  }
  step('whole', refusal(() => create(body)))
  step('parse', () => JSON.parse(body.toString('utf8')))
  const json = JSON.parse(body.toString('utf8'))
  step('check', () => jsonToLex(json, options))
  const lex = jsonToLex(json, options)
  step('input', () => schema.parse(lex, options))
  const { record, rkey = '3l6oveex3ii2l' } = schema.parse(lex, options)
  step('record', refusal(() => validateRecord(record, rkey, { validationPath: ['record'] })))
  if (!isRefused) step('encode', () => encode(record))
}

const uri = 'at://did:plc:ewvi7nxzyoun6zhxrhs64oiz/app.bsky.feed.post/3l6oveex3ii2l'
const cid = 'bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a'
for (const name of names) {
  const record = readFileSync(join(inputs, `${name}.cbor`))
  time('getRecord', name, 'whole', record.length, () => Buffer.from(lexStringify({ uri, cid, value: cborToLexRecord(record) })))
  time('listRecords', name, 'whole', record.length * 100, () => {
    const records = []
    for (let i = 0; i < 100; i++) records.push({ uri, cid, value: cborToLexRecord(record) })
    return Buffer.from(lexStringify({ records }))
  })
}

for (const line of readFileSync(join(inputs, 'queries.tsv'), 'utf8').trim().split('\n')) {
  const [name, method, ...parts] = line.split('\t')
  const parameters = getMain(method.split('.').reduce((it, part) => it[part], { com })).parameters
  const query = new URLSearchParams()
  for (let i = 0; i < parts.length; i += 2) query.append(parts[i], parts[i + 1])
  const size = parts.join(' ').length + 1
  time('params', name, 'check', size, () => parameters.fromURLSearchParams(query))
  if (kept === undefined) throw new Error('no parameters')
}
