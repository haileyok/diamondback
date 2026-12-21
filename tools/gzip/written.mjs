// node written.mjs FOLDER: node decodes what crates/gzip wrote, NAME.gz and NAME.parts to NAME.
import fs from 'fs'
import zlib from 'zlib'
const folder = process.argv[2], names = fs.readdirSync(folder).filter(name => /\.(gz|parts)$/.test(name))
for (const name of names) {
  const packed = fs.readFileSync(`${folder}/${name}`), want = fs.readFileSync(`${folder}/${name.replace(/\.(gz|parts)$/, '')}`)
  const { buffer, engine } = zlib.gunzipSync(packed, { info: true })
  if (!buffer.equals(want) || engine.bytesWritten !== packed.length) throw new Error(name)
}
console.log(`node decodes ${names.length} files to what went in`)
