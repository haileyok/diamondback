// What the reference says about texts that src/accounts/rules.rs makes again from the same numbers, so that neither side has a
// list of them. Writes accounts.txt.
//
//   node accounts.mjs REFERENCE [COUNT] > accounts.txt
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a. Each line is a name, how many texts there are, and a bit
// for each, in hex: the first text's is the highest bit of the first digit.
import { createRequire } from 'node:module'
import { join } from 'node:path'

const [reference, count = '20000'] = process.argv.slice(2)
const pds = join(reference, 'packages/pds')
const require = createRequire(join(pds, 'package.json'))
const { hasExplicitSlur } = await import(join(pds, 'dist/handle/explicit-slurs.js'))
const { isEmailValid } = require('@hapi/address')
const { isDisposableEmail } = require('disposable-email-domains-js')

/** xorshift32 */
let state = 0
const next = (below) => {
  state ^= state << 13
  state ^= state >>> 17
  state ^= state << 5
  return (state >>> 0) % below
}

const text = (pieces, most) => {
  let out = ''
  for (let left = 1 + next(most); left > 0; left--) out += pieces[next(next(4) ? 8 : pieces.length)]
  return out
}

// All of these are in rules.rs too. A shape has the pieces that may come at each place, and `~` is none.
const SHAPES = [
  'c h/H 1/i/I/l n/N k s/S/~',
  'c o/O/0 o/O/0 n/N s/S/~',
  'f a/A/4/@ g/G g/G/~ o/0/e/E/3/i/I/1/l/~ t/T/~ t/~ r/R/~ y/ie/1E/l3/~ s/~',
  'k i/I/1/l/y/Y k e/E/3 r/R/~ y/ie/i3/~ s/ss/S/~',
  'n/N i/I/1/l/o/O/a/A/4 g/q/G g/q/G let/l3t/er/e/a/A/nog/n0q/a4/4/~ r/R/~ s/~',
  't/T r/R a/A/4 a/4/aaa/~ n/N n/N/~ ie/l3/y/Y/er/3R s/S/~',
].map((shape) => shape.split(' ').map((place) => place.split('/')))
const JUNK = 'a b c e g i n o r s t x K 0 1 4 9 @ - . _ : ~ -- ._'.split(' ')

const slur = () => {
  let out = next(3) ? '' : JUNK[next(JUNK.length)]
  for (const place of SHAPES[next(SHAPES.length)]) {
    const piece = place[next(place.length)]
    const chance = next(40)
    if (chance === 0) out += JUNK[next(JUNK.length)]
    else if (chance === 1) out += piece + piece
    else if (chance === 2) out += piece + '-._'[next(3)]
    else if (piece !== '~') out += piece
  }
  return next(3) ? out : out + JUNK[next(JUNK.length)]
}

// The first eight pieces, which are mostly fine, come more often.
const LOCAL = ['a', 'b', 'Cd', '9', '.', '_', '+', "'", '..', '-', '"', '`{!', ' ', '\t', '(', ',', ':', '\\', '@', 'é', '中', '\u0308', '\u200b', '\u{1f600}', 'x'.repeat(30), 'é'.repeat(16)]
const DOMAIN = ['a', 'Z', 'd-e', 'com', '.', '.', '.', 'co.uk', 'b', '9', '-', '--', '_', ' ', '@', '!', 'xn--', '\t', 'mailinator.com', 'MAILINATOR.com', 'x'.repeat(31), 'example.', '[', '1.2.3.4']
const WIDE = ['é', '中', 'com', 'a', '.', '.', '.', 'ü', ...DOMAIN, 'ß', '\u0308', 'İ', '。', '．', '\u200d', '\u00ad', '\u{1f600}', 'ا', 'é'.repeat(40), 'Ａ', '①', 'xn--mnchen-3ya', '\u0378']

const CASES = {
  slurs: [1, slur, (it) => hasExplicitSlur(it)],
  emails: [2, () => text(LOCAL, 4) + '@' + text(DOMAIN, 6), (it) => isEmailValid(it) && !isDisposableEmail(it)],
  'wide-emails': [3, () => text(LOCAL, 2) + '@' + text(WIDE, 6), (it) => isEmailValid(it) && !isDisposableEmail(it)],
}

for (const [name, [seed, make, says]] of Object.entries(CASES)) {
  state = seed
  let bits = ''
  for (let i = 0; i < Number(count); i++) bits += says(make()) ? '1' : '0'
  process.stdout.write(`${name} ${count} ${bits.match(/.{1,4}/g).map((four) => parseInt(four.padEnd(4, '0'), 2).toString(16)).join('')}\n`)
  process.stderr.write(`${name}: ${bits.replaceAll('0', '').length} of ${count}\n`)
}
