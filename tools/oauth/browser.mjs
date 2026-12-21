// Drives a browser through our sign-in page, and past the page of a site that would like to have it. For browser.py, which has the box around this.
//
//   node browser.mjs MODULES PORT BROWSER FOLDER > what it saw, as JSON
//
// Every name that the browser asks for is this program: it passes on what is for our server, and is the app and the other site itself.
import { spawn } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import https from 'node:https'
import { join } from 'node:path'
import { HERE, client, hosted, loopback, network, send } from './app.mjs'

const [, port, browser, folder] = process.argv.slice(2)
const EVIL = 'https://evil.example.com'
const PASSWORD = 'a password of the test'
const pause = (ms) => new Promise((done) => setTimeout(done, ms))

// ---- Everybody whom the browser talks to

/** What our server was asked, what the app got, the last of it in full, and what the other site shows. */
let asked = []
let arrived = []
let answer = new URLSearchParams()
let theirs = ''
/** What happens to our server's answers on their way. */
let change = () => undefined

const note = (scheme) => (request, response) => {
  const url = new URL(request.url, `${scheme}://${request.headers.host}`)
  if (url.pathname === '/callback') {
    arrived.push({ place: url.origin + url.pathname, names: [...url.searchParams.keys()], referer: request.headers.referer ?? null })
    answer = url.searchParams
  }
  response.setHeader('Content-Type', 'text/html')
  response.end(url.origin === EVIL ? theirs : '<title>elsewhere</title>')
}
const front = https.createServer({ key: readFileSync(join(folder, 'key.pem')), cert: readFileSync(join(folder, 'cert.pem')) }, (request, response) => {
  if (request.headers.host !== 'pds.test') return note('https')(request, response)
  asked.push({ line: `${request.method} ${request.url.split('?')[0]}`, headers: request.headers })
  const options = { host: '127.0.0.1', port, method: request.method, path: request.url, headers: { ...request.headers, 'X-Forwarded-For': '10.8.0.1' } }
  request.pipe(
    http.request(options, (answer) => {
      change(answer.headers)
      response.writeHead(answer.statusCode, answer.headers)
      answer.pipe(response)
    }),
  )
})
await new Promise((done) => front.listen(0, '127.0.0.1', done))
await new Promise((done) => http.createServer(note('http')).listen(8080, '127.0.0.1', done))

// ---- The browser, by its own protocol

const chrome = spawn(browser, [
  '--remote-debugging-port=0', `--user-data-dir=${join(folder, 'profile')}`, '--no-sandbox', '--disable-gpu', '--no-first-run', '--disable-background-networking',
  '--ignore-certificate-errors', `--host-resolver-rules=MAP * 127.0.0.1:${front.address().port}, EXCLUDE 127.0.0.1`, 'about:blank',
])
const address = await new Promise((done, fail) => {
  let said = ''
  chrome.stderr.on('data', (part) => {
    said += part
    const found = said.match(/DevTools listening on (\S+)/)
    if (found) done(found[1])
  })
  chrome.on('exit', () => fail(new Error(`the browser ended: ${said}`)))
})
const line = new WebSocket(address)
await new Promise((done) => line.addEventListener('open', done))
const waiting = new Map()
const complaints = []
let count = 0
line.addEventListener('message', ({ data }) => {
  const message = JSON.parse(data)
  if (message.id) {
    const { done, fail } = waiting.get(message.id)
    waiting.delete(message.id)
    return message.error ? fail(new Error(message.error.message)) : done(message.result)
  }
  if (message.method === 'Log.entryAdded') complaints.push(message.params.entry.text)
  if (message.method === 'Runtime.exceptionThrown') complaints.push(message.params.exceptionDetails.text)
})
const command = (method, params = {}, sessionId) =>
  new Promise((done, fail) => {
    waiting.set(++count, { done, fail })
    line.send(JSON.stringify({ id: count, method, params, sessionId }))
  })

/** A new window, for one thing to try. */
const open = async (url) => {
  const { targetId } = await command('Target.createTarget', { url: 'about:blank' })
  const { sessionId } = await command('Target.attachToTarget', { targetId, flatten: true })
  const tell = (method, params) => command(method, params, sessionId)
  const run = async (expression) => (await tell('Runtime.evaluate', { expression, userGesture: true, returnByValue: true })).result.value
  await tell('Page.enable')
  await tell('Log.enable')
  /** Until something is so. */
  const until = async (what) => {
    for (let tries = 0; tries < 200; tries += 1) {
      if (await run(`document.readyState === 'complete' && (${what})`).catch(() => false)) return pause(50)
      await pause(50)
    }
    throw new Error(`it never came to this: ${what}. ${await run('location.href + document.body.innerText')}`)
  }
  const go = async (place) => {
    await tell('Page.navigate', { url: place })
    await until(`location.href.startsWith(${JSON.stringify(place.slice(0, 40))})`)
  }
  await go(url)
  return { run, until, go, tell }
}

// ---- What there is to try

const made = await send('10.8.0.2', '/xrpc/com.atproto.server.createAccount', {
  method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ handle: 'alice.pds.test', email: 'alice@mail.test', password: PASSWORD }),
})
if (made.status !== 200) throw new Error(`createAccount: ${made.status} ${await made.text()}`)

const app = client(hosted, network('10.8.0.3'))
const link = async (metadata) => (await (metadata ? client(metadata, network('10.8.0.3')) : app).authorize(HERE, { state: 'mine' })).href
const fill = (identifier, password) => `for (const [name, value] of [['identifier', '${identifier}'], ['password', '${password}']]) document.querySelector('[name=' + name + ']').value = value`
const press = (answer) => `document.querySelector('button[value=${answer}]').click()`
const heading = `document.querySelector('h1')?.innerText`
const fresh = () => ([asked, arrived] = [[], []])
/** What came of a form: whose the browser said that it is, what the page said, and what the app got. */
const outcome = async (page) => {
  await page.until(`location.href === '${HERE}/oauth/authorize' || location.href === '${LIST}'`)
  return { origin: asked.find((one) => one.line.startsWith('POST'))?.headers.origin ?? null, says: await page.run(heading), arrived }
}
const found = {}

let page = await open(await link())
found.page = [await page.run(heading), await page.run(`getComputedStyle(document.querySelector('main')).maxWidth`)]
found.fetched = asked.map((one) => one.line)
found.complaints = [...complaints]
await page.run(`document.body.append(Object.assign(document.createElement('script'), { textContent: 'window.ran = true' }))`)
found.script = (await page.run('window.ran')) ? 'ran' : "didn't run"
await page.run(fill('alice.pds.test', 'nope'))
await page.run(press('allow'))
await page.until(`document.querySelector('.bad')`)
// For whoever wants to see it
writeFileSync(join(folder, 'page.png'), Buffer.from((await page.tell('Page.captureScreenshot')).data, 'base64'))
found.wrong = await page.run(`[document.querySelector('.bad').innerText, document.querySelector('[name=identifier]').value, document.querySelector('[name=password]').value]`)
fresh()
await page.run(fill('alice.pds.test', PASSWORD))
await page.run(press('allow'))
await page.until(`document.title === 'elsewhere'`)
found.allowed = arrived
const kept = answer
const { origin, 'sec-fetch-site': site, 'sec-fetch-dest': dest } = asked[0].headers
found.sent = { origin, 'sec-fetch-site': site, 'sec-fetch-dest': dest }

fresh()
await page.go(await link())
await page.run(fill('alice.pds.test', PASSWORD))
await page.run(`document.querySelector('[name=password]').focus()`)
for (const type of ['keyDown', 'keyUp']) await page.tell('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' })
await page.until(`document.title === 'elsewhere'`)
found.entered = arrived

// The app comes for its tokens, so it is in the list. The first code it keeps back, and that is there too.
const { session } = await app.callback(answer)
const says = async () => (await session.fetchHandler('/xrpc/com.atproto.server.getSession')).status
const LIST = `${HERE}/account`
const list = `[...document.querySelectorAll('h1, h2, .note, .bad, section button')].map((one) => one.innerText)`
const waits = `document.body.innerText.includes("It hasn't used that yet")`
fresh()
page = await open(LIST)
found.asksWho = [await page.run(heading), await page.run(`document.querySelectorAll('form').length`)]
await page.run(fill('alice.pds.test', PASSWORD))
await page.run(`document.querySelector('form button').click()`)
await page.until(`document.querySelector('section')`)
writeFileSync(join(folder, 'list.png'), Buffer.from((await page.tell('Page.captureScreenshot')).data, 'base64'))
// What it can do is behind a line that opens without a script of ours.
const shown = `[...document.querySelectorAll('li')].map((one) => one.checkVisibility()).join(' ')`
found.list = [await page.run(list), await page.run(waits), await page.run(shown), (await page.run(`document.querySelector('summary').click()`), await page.run(shown)), await says()]
await page.run(`document.querySelector('section button').click()`)
await page.until(`document.querySelector('.note')`)
const late = await app.callback(kept).then(() => 'gets in', (error) => (error.cause ?? error).error ?? error.message)
found.listLess = [await page.run(list), await page.run(waits), late, await says()]
await page.run(`document.querySelector('section button').click()`)
await page.until(`!document.querySelector('section')`)
found.listAfter = [await page.run(list), await page.run('location.href'), await says()]
found.listFetched = asked.filter((one) => !one.line.includes('/xrpc/')).map((one) => one.line)

for (const [name, metadata] of [['denied', undefined], ['local', loopback]]) {
  fresh()
  await page.go(await link(metadata))
  await page.run(press('deny'))
  await page.until(`document.title === 'elsewhere'`)
  found[name] = arrived
}

// The other site: with our page in a frame, with forms like ours, and with a window that it opens.
const url = await link()
/** Where the frame is in the end, without the query, and whether the other site still has a hold of the window. */
const held = async (url) => {
  theirs = `<title>evil</title><iframe src="${url.replaceAll('&', '&amp;')}"></iframe>`
  page = await open(`${EVIL}/frame`)
  await pause(500)
  const { frameTree } = await page.tell('Page.getFrameTree')
  theirs = '<title>evil</title>'
  page = await open(`${EVIL}/window`)
  await page.run(`window.other = window.open(${JSON.stringify(url)}); 0`)
  await pause(1500)
  return [frameTree.childFrames[0].frame.url.split('?')[0], (await page.run('window.other.closed')) ? 'closed' : 'open']
}
found.held = await held(url)
found.listHeld = await held(LIST)
change = (headers) => ['x-frame-options', 'content-security-policy', 'cross-origin-opener-policy'].forEach((name) => delete headers[name])
found.bare = await held(url)
change = () => undefined

const query = new URL(url).searchParams
const form = (answer, more = '') =>
  `<title>evil</title>${more}<form method="post" action="${HERE}/oauth/authorize">` +
  Object.entries({ client_id: query.get('client_id'), request_uri: query.get('request_uri'), identifier: 'alice.pds.test', password: answer === 'allow' ? PASSWORD : '', answer })
    .map(([name, value]) => `<input name="${name}" value="${value.replaceAll('&', '&amp;')}">`)
    .join('') +
  '</form>'
for (const [name, body] of [['foreign', form('deny')], ['hidden', form('deny', '<meta name="referrer" content="no-referrer">')], ['login', form('allow')]]) {
  theirs = body
  page = await open(`${EVIL}/${name}`)
  fresh()
  await page.run(`document.querySelector('form').submit()`)
  found[name] = await outcome(page)
}

theirs = `<title>evil</title><form method="post" action="${LIST}"><input name="identifier" value="alice.pds.test"><input name="password" value="${PASSWORD}"></form>`
page = await open(`${EVIL}/list`)
fresh()
await page.run(`document.querySelector('form').submit()`)
found.listForeign = await outcome(page)

change = (headers) => (headers['referrer-policy'] = 'no-referrer')
page = await open(url)
fresh()
await page.run(press('deny'))
found.planted = await outcome(page)

console.log(JSON.stringify(found))
chrome.removeAllListeners('exit')
chrome.kill()
process.exit(0)
