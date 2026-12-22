// The secret of a request, and MACs. Every field is hex, or `-` if it is empty, but for the first, DIDs and words. PROFILE is commit or record.
//
//   request PROFILE HEADER VERDICT LABEL SHARE PARAMS       parseMacRequest. VERDICT is `ok`, `none` if nobody asks, or the error's message
//   ask PROFILE SHARE HEADER                                formatMacRequest
//   share KEY SHARE VERDICT                                 decapsulate with this secret key: `ok`, or the error's message
//   commit KEY ONCE SHARE HEADER REPO SPACE REV DATA COVERED INPUT SIGNATURE      createCommitMacHeaders for a syncer with the secret key ONCE, who sent HEADER
//   record KEY ONCE SHARE HEADER URI CID COVERED INPUT SIGNATURE
//   check-commit KEY ONCE REPO SPACE REV DATA COVERED INPUT SIGNATURE VERDICT     verifyCommitMac by that syncer. KEY is the host's public one, and a field is `none` without its header
//   check-record KEY ONCE URI CID COVERED INPUT SIGNATURE VERDICT
import { createHmac } from 'node:crypto'
import { NOW, damaged, hex, line, load, outcome, pick, some, text } from './common.mjs'

const { P256Keypair, Secp256k1Keypair, bytesToMultibase, parseDidKey } = await load('crypto/dist/index.js')
const space = await load('space/dist/index.js')
const { cidForCbor } = await load('lex/lex-data/dist/index.js')
const { TID } = await load('common/dist/index.js')

const profiles = { commit: space.COMMIT_MAC_PROFILE, record: space.RECORD_MAC_PROFILE }
const verdict = ({ code, message }) => (code ? text(message) : 'ok')

// ---- Requests
const share = 'did:key:zDnaerDaTF5BXEavCrfRZEk316dpbLsfPDZ3WJ5hRTPFU2169'
const params = (name = 'atproto-space-commit', rest = '') => `("${name}";sf);keyid="${share}";tag="${name}"${rest}`
for (const profile in profiles) line('ask', profile, share, text(space.formatMacRequest(profiles[profile], share)))
const commit = params()
const requests = [
  '', ' ', '???', `mac=${commit}`, `  mac=${commit}  `, `m=${commit}`, `*-_.0=${commit}`, `M=${commit}`, `mac=${commit};alg="hmac-sha256"`, `mac=${commit};alg=hmac-sha256`,
  `mac=${commit};alg="ecdsa-p256-sha256"`, `mac=${commit};alg`, `mac=${commit};created=1700000000`, `mac=${commit};expires=1`, `mac=${commit};nonce="a"`, `mac=${commit};x`,
  `a=${commit}, b=${commit}`, `a=${commit}, a=${commit}`, `a=1, a=${commit}`, `a=${commit}, a=1`, `other=("content-digest");tag="other", m=${commit}`, `m=${commit},o=("x")`, `m=${commit},`,
  `m=${commit} ,\t o=1`, `m=${commit},,o=1`, `mac=${params('atproto-space-record')}`, `a=${commit}, b=${params('atproto-space-record')}`, `mac=("atproto-space-commit";sf);tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf);tag="atproto-space-commit";keyid="${share}"`, `mac=("atproto-space-commit";sf);keyid="key-1";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf);keyid=did:key:zDna;tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf);keyid=1;tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf);keyid="did:web:x.test";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf);keyid="${share}#x";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf);keyid="did:web:x";keyid="${share}";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf);tag="other";keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit");keyid="${share}";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf=?0);keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf=?1);keyid="${share}";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf;sf);keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf;bs);keyid="${share}";tag="atproto-space-commit"`, `mac=(atproto-space-commit;sf);keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf "authorization");keyid="${share}";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf "atproto-space-commit";sf);keyid="${share}";tag="atproto-space-commit"`,
  `mac=( "atproto-space-commit"; sf ) ;keyid="${share}";tag="atproto-space-commit"`, `mac=(  "atproto-space-commit";  sf  );  keyid="${share}";  tag="atproto-space-commit"`,
  `mac=();keyid="${share}";tag="atproto-space-commit"`, `mac="atproto-space-commit";sf;keyid="${share}";tag="atproto-space-commit"`, `mac;keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf);keyid="${share}";tag=atproto-space-commit`, `mac=("atproto-space-commit";sf);keyid="${share}";tag="Atproto-Space-Commit"`,
  `mac=("atproto\\-space-commit";sf);keyid="${share}";tag="atproto-space-commit"`, `mac=("a\\"b";sf);keyid="${share}";tag="atproto-space-commit"`, `mac=("a\\\\b\\"";sf);keyid="${share}";tag="atproto-space-commit"`,
  `mac=("atproto-space-commit";sf=1);keyid="${share}";tag="atproto-space-commit"`, `mac=("atproto-space-commit";sf=0.5);keyid="${share}";tag="atproto-space-commit"`,
]
const ask = async (profile, header) => {
  const said = await outcome(() => space.parseMacRequest(header, profiles[profile]))
  const { label, keyShare, signatureParams } = said.value ?? {}
  line('request', profile, text(header), said.code || said.value ? verdict(said) : 'none', label ?? '-', keyShare ?? '-', signatureParams ? text(signatureParams) : '-')
}
// A member besides, which is no request: right, or broken in its own way
for (const other of ['1', '-1', '0', '-0', '1.5', '1.25', '1.125', '1.1250', '1.', '-', '--1', '999999999999999', '1000000000000000', '999999999999.999', '1000000000000.1', '"a"', '"a', '"\\a"', '"\\"', 'a', '*a', '*', '?0', '?1', '?2', '?', ':YQ==:', ':YQ:', ':Y:', '::', ':YQ', ':Y-:', '@', '(', '()', '( )', '(1 2)', '(1  2)', '(1\t2)', '(\t1)', '(1,2)', '(1)2', '(1)(2)', '(1 (2))', '1;a', '1;a=1', '1;a=(1)', '1; a', '1 ;a', '1;\ta', '1;A', '1;', '1;a;a=2', 'é'])
  requests.push(`x=${other}, mac=${commit}`)
requests.push(`x, mac=${commit}`, `x;a, mac=${commit}`, `9x=1, mac=${commit}`, `x =1, mac=${commit}`, `mac=(\t"atproto-space-commit";sf);keyid="${share}";tag="atproto-space-commit"`)
for (const header of requests) for (const profile in profiles) await ask(profile, header)
for (let i = 0; i < 1500; i++) await ask('commit', damaged(pick([`mac=${commit}`, `a=("x" "y";b=1;c=2.5);tag="z";n=:YWJj:, m=${commit};alg="hmac-sha256"`])))

// ---- Shares
const keys = await Promise.all(Array.from({ length: 5 }, () => some(32).toString('hex')).map(async (secret) => ({ secret, pair: await P256Keypair.import(secret) })))
const { secret, pair } = keys[0]
const bytes = parseDidKey(pair.did()).keyBytes
const compressed = Buffer.concat([Buffer.from([2 + (bytes[64] & 1)]), bytes.subarray(1, 33)])
const p = 2n ** 256n - 2n ** 224n + 2n ** 192n + 2n ** 96n - 1n
const x = (n) => Buffer.from(n.toString(16).padStart(64, '0'), 'hex')
const shares = [
  ...keys.map(({ pair }) => pair.did()), (await Secp256k1Keypair.import(some(32))).did(), 'did:web:x.test', 'did:key:', 'did:key:z', 'did:key:zDna', 'did:key:zQ3sh', 'did:key:x', 'did:plc:ewvi7nxzyoun6zhxrhs64oiz',
  pair.did().replace('zDn', 'zDm'), pair.did() + '1', pair.did().replace('did:key:z', 'did:key:z1'), pair.did().slice(0, -1), pair.did().replace('did:key:z', 'did:key:'), pair.did().replace('did:key:z', 'did:key:Z'),
  ...[bytes, compressed.subarray(0, 32), Buffer.concat([compressed, Buffer.from([0])]), Buffer.concat([Buffer.from([4]), compressed.subarray(1)]), Buffer.concat([Buffer.from([0]), compressed.subarray(1)]),
    Buffer.concat([Buffer.from([2]), x(p)]), Buffer.concat([Buffer.from([2]), x(p - 1n)]), Buffer.concat([Buffer.from([2]), x(p - 3n)]), Buffer.concat([Buffer.from([3]), x(0n)]), Buffer.concat([Buffer.from([2]), x(1n)]), Buffer.concat([Buffer.from([2]), x(5n)]),
    Buffer.concat([Buffer.from([2]), x(p + 5n)])].map((point) => `did:key:${bytesToMultibase(Buffer.concat([Buffer.from([0x80, 0x24]), point]), 'base58btc')}`),
  `did:key:z${'2'.repeat(5000)}`,
]
for (const it of shares) line('share', secret, it, verdict(await outcome(() => space.decapsulate(pair, it))))

// ---- Answers
const spaces = ['at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default', "at:space/did:web:example.com/com.example.a/~.:-_"]
const repos = ['did:plc:ewvi7nxzyoun6zhxrhs64oiz', 'did:web:alice.example.com', 'did:example:a%20b']
const cids = await Promise.all(Array.from({ length: 4 }, () => cidForCbor(some(20))))
const some_commit = (i) => ({ ver: 1, repo: pick(repos), space: pick(spaces), rev: TID.fromTime((NOW + i) * 1000, i).toString(), data: some(32) })
const some_uri = () => `${pick(spaces)}/${pick(repos)}/app.bsky.feed.post/${pick(['self', '3jui7kd54zh2y', '~.:-_'])}`
const fields = (it) => [it.repo, it.space, it.rev, hex(it.data)]
const three = (headers, profile) => [headers[profiles[profile]], headers['signature-input'], headers.signature]
const say = (it) => (it === undefined || it === null ? 'none' : text(it))
const made = []
for (let i = 0; i < 40; i++) {
  const [host, once] = [pick(keys), pick(keys)]
  for (const profile in profiles) {
    const labels = ['mac', 'sig1', '*x']
    const header = `${pick(labels)}=("${profiles[profile]}";sf);${pick([`keyid="${once.pair.did()}";tag="${profiles[profile]}"`, `tag="${profiles[profile]}";keyid="${once.pair.did()}"`, `alg="hmac-sha256";tag="${profiles[profile]}";keyid="${once.pair.did()}"`])}`
    const request = space.parseMacRequest(header, profiles[profile])
    const params = { ...request, sharedSecret: space.decapsulate(host.pair, request.keyShare) }
    if (profile === 'commit') {
      const it = some_commit(i)
      const { headers } = space.createCommitMacHeaders(it, params)
      line('commit', host.secret, once.secret, once.pair.did(), text(header), ...fields(it), ...three(headers, profile).map(text))
      made.push({ profile, host, once, it, headers, params })
    } else {
      const it = { uri: some_uri(), cid: pick(cids) }
      const { headers } = space.createRecordMacHeaders(it.uri, it.cid, params)
      line('record', host.secret, once.secret, once.pair.did(), text(header), text(it.uri), it.cid, ...three(headers, profile).map(text))
      made.push({ profile, host, once, it, headers, params })
    }
  }
}

// ---- What a syncer says of an answer
const check = async ({ profile, host, once, it, covered, input, signature }) => {
  // Both sides come to the same secret, and `encapsulate` doesn't take a key of ours.
  const encapsulation = { keyShare: once.pair.did(), sharedSecret: space.decapsulate(host.pair, once.pair.did()) }
  const headers = { get: (name) => ({ [profiles[profile]]: covered, 'signature-input': input, signature })[name] ?? null }
  const said = await outcome(() =>
    profile === 'commit' ? space.verifyCommitMac(it, { ...encapsulation, headers }) : space.verifyRecordMac(it.uri, it.cid, { ...encapsulation, headers }),
  )
  const what = profile === 'commit' ? fields(it) : [text(it.uri), it.cid]
  line(`check-${profile}`, host.pair.did(), once.secret, ...what, say(covered), say(input), say(signature), said.code === undefined ? 'ok' : said.code === 'InvalidSpaceMac' ? text(said.message) : 'other')
}
for (const one of made.slice(0, 12)) {
  const { profile, host, once, it, headers, params } = one
  const [covered, input, signature] = three(headers, profile)
  const name = profiles[profile]
  // A MAC by the host over another text or with other parameters.
  const again = (list, text = covered, label = 'mac') => ({
    covered: text,
    input: `${label}=${list}`,
    signature: `${label}=:${createHmac('sha256', params.sharedSecret).update(`"${name}";sf: ${text}\n"@signature-params": ${list}`).digest('base64')}:`,
  })
  const right = { profile, host, once, it, covered, input, signature }
  const list = `("${name}";sf);tag="${name}"`
  const base64 = /:([^:]*):$/.exec(signature)[1]
  const others = [
    {}, { host: keys.find((key) => key !== host) }, { once: keys.find((key) => key !== once) }, { covered: undefined }, { input: undefined }, { signature: undefined }, { covered: '' }, { input: '' }, { signature: '' },
    { covered: covered.replaceAll(', ', ',') }, { covered: covered.replaceAll(', ', ' ,\t ') }, { covered: `${covered}, more=1` }, { covered: covered.replace(/, [^,]*$/, '') }, { covered: covered.replace(/3/, '4') }, { covered: covered.replace('=', ' =') },
    { signature: signature.replace('=:', '=:A') }, { signature: signature.replace(/=:$/, ':') }, { signature: `${signature};x` }, { signature: signature.replace('=:', '=":').replace(/$/, '"') },
    { signature: `a=:AAAA:, ${signature}` }, { signature: `${signature}, a=(1 2)` }, { signature: signature.replace(/^[^=]*/, 'other') }, { signature: `${signature}, ${signature.replace(base64, 'AAAA')}` },
    { signature: signature.replace(base64, Buffer.concat([Buffer.from(base64, 'base64'), Buffer.from([0])]).toString('base64')) }, { signature: signature.replace(base64, Buffer.from(base64, 'base64').subarray(0, 31).toString('base64')) }, { signature: signature.replace(base64, '') }, ...[0, 15, 30, 31].map((at) => ({ signature: signature.replace(base64, Buffer.from(base64, 'base64').map((byte, i) => (i === at ? byte ^ 1 : byte)).toString('base64')) })),
    ...[0, 31].map((at) => ({ signature: signature.replace(base64, Buffer.from(base64, 'base64').map((byte, i) => (i === at ? byte : byte ^ 0x55)).toString('base64')) })),
    { signature: signature.replace(base64, '=' + base64) }, { signature: signature.replace(base64, base64.replace(/^..../, '$&=')) },
    again(list), again(`${list};alg="hmac-sha256"`), again(`${list};alg="hmac-sha512"`), again(`${list};alg=hmac-sha256`), again(`${list};keyid="did:key:zDnaOther"`), again(`${list};keyid="${once.pair.did()}"`), again(`${list};created=1700000000;x=?0;y;z=-1.25;b=:AAAA:;t=a/b`),
    again(`("${name}");tag="${name}"`), again(`("${name}";sf "x");tag="${name}"`), again(`("${name}";sf);tag="other"`), again(list, covered, 'other'),
    { ...again(list), input: `mac=${list}, b=${list}` }, { ...again(list), input: `b=("x");tag="z", mac=${list}` },
    again(list, covered.replace('"', '')), again(list, `${covered}, more=("a";b=1 c);d=2`), again(list, `x=1.5, ${covered}`), again(list, covered.replace(/=/, ';p=1;q="\\"\\\\"=')), again(list, covered.replace(/, /, ';p=1;q="\\"\\\\", ')),
    ...(profile === 'commit'
      ? [again(list, covered.replace('ver=1', 'ver=2')), again(list, covered.replace('ver=1', 'ver=1.5')), again(list, covered.replace('ver=1', 'ver="1"')), again(list, covered.replace('ver=1', 'ver')), again(list, covered.replace('ver=1', 'ver=(1)')),
          again(list, covered.replace('ver=1, ', '') + ', ver=1'), again(list, covered.replace(/data=:/, 'data=:A')), again(list, covered.replace(/data=:([^:]*):/, 'data="$1"')), again(list, covered.replace('=:', ':').replace('data', 'data=')),
          { it: { ...it, rev: it.rev.replace(/.$/, '2') } }, { it: { ...it, repo: 'did:web:other.test' } }, { it: { ...it, space: it.space + 'x' } }, { it: { ...it, data: some(32) } }, { it: { ...it, data: new Uint8Array(32) } }]
      : [{ it: { ...it, uri: it.uri + 'x' } }, { it: { ...it, cid: cids.find((cid) => cid !== it.cid) } }]),
  ]
  for (const other of others) await check({ ...right, ...other })
  for (let i = 0; i < 40; i++) {
    const which = pick(['covered', 'input', 'signature'])
    await check({ ...right, [which]: damaged(right[which]) })
  }
}
// A commit's MAC isn't one for a record, nor the other way round.
const [a, b] = made
await check({ ...b, covered: a.headers[profiles.commit], input: a.headers['signature-input'], signature: a.headers.signature })
await check({ ...a, covered: b.headers[profiles.record], input: b.headers['signature-input'], signature: b.headers.signature })
