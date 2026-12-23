// Moves an account with PDS MOOver's own code in Chromium: signs in at the old server on that server's page (OAuth), and lets moover-page.ts do the rest.
//
//   node moover.mjs build REFERENCE MOOVER FILE        makes the page's script. MOOVER is a checkout of PDS MOOver with its dependencies (pnpm install)
//   node moover.mjs metadata REFERENCE MOOVER ORIGIN   prints what the page says of itself as an app
//   node moover.mjs move REFERENCE <<< JSON            with page, did, password, old (ours, theirs or cocoon), code (a program that prints the code from the mail), and what moover-page.ts is given
//
// What it prints is JSON: what the page found, or `error`, and what the browser complained of.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [, , what, reference, checkout, out] = process.argv

if (what === 'build' || what === 'metadata') {
  const vite = createRequire(join(resolve(checkout), 'web-ui/package.json')).resolve('vite')
  const { build } = createRequire(vite)('esbuild')
  const lib = join(resolve(checkout), 'web-ui/src/lib')
  const both = "export * from './main.ts'; export { setEndpoints } from './config.ts'"
  const places = {
    name: 'places',
    setup(it) {
      const inside = (one, path) => it.resolve(path, { resolveDir: lib, kind: one.kind })
      it.onResolve({ filter: /^moover\/main$/ }, () => ({ path: 'main', namespace: 'both' }))
      it.onLoad({ filter: /.*/, namespace: 'both' }, () => ({ contents: both, resolveDir: join(resolve(checkout), 'packages/moover/lib'), loader: 'ts' }))
      it.onResolve({ filter: /^(web-ui|\$lib)\// }, (one) => inside(one, one.path.replace(/^(web-ui|\$lib)\//, './')))
      it.onResolve({ filter: /^\$env\// }, (one) => ({ path: one.path, namespace: 'env' }))
      it.onLoad({ filter: /.*/, namespace: 'env' }, () => ({ contents: 'export const env = {}' }))
      // What the page itself needs is in the checkout too.
      it.onResolve({ filter: /^@atproto\/oauth-client-browser$/ }, (one) => (one.resolveDir.startsWith(import.meta.dirname) ? inside(one, one.path) : undefined))
    },
  }
  const usual = { bundle: true, plugins: [places], loader: { '.svg': 'text', '.webp': 'binary' }, logLevel: 'error' }
  if (what === 'build') {
    await build({ ...usual, entryPoints: [join(import.meta.dirname, 'moover-page.ts')], format: 'iife', target: 'es2023', outfile: out })
  } else {
    // The document that the app's client_id names. `out` is the page's origin.
    const contents = `import { buildClientMetadata } from 'web-ui/oauth/clientMetadata'; console.log(JSON.stringify(buildClientMetadata(${JSON.stringify(out)})))`
    const { outputFiles } = await build({ ...usual, stdin: { contents, resolveDir: lib }, format: 'esm', platform: 'node', write: false })
    await import(`data:text/javascript;base64,${Buffer.from(outputFiles[0].contents).toString('base64')}`)
  }
  process.exit()
}

const given = JSON.parse(readFileSync(0, 'utf8'))
const puppeteer = (await import(pathToFileURL(createRequire(join(resolve(reference), 'packages/pds/package.json')).resolve('puppeteer')).href)).default
const browser = await puppeteer.launch({ headless: true, args: ['--no-sandbox', '--ignore-certificate-errors', '--disable-background-networking'], acceptInsecureCerts: true })
const complaints = []
let found
const page = await browser.newPage()
try {
  page.setDefaultTimeout(60_000)
  page.on('pageerror', (error) => complaints.push(`${error}`))
  page.on('requestfailed', (request) => complaints.push(`${request.method()} ${request.url().slice(0, 120)}: ${request.failure()?.errorText}`))
  await page.exposeFunction('code', () => execFileSync(given.code[0], given.code.slice(1)).toString().trim())
  await page.goto(given.page)
  const button = async (text) => (await page.waitForSelector(`button:not([disabled])::-p-text(${text})`, { visible: true })).evaluate((one) => one.click())
  // The page goes away while it is asked, so there is no answer.
  const left = page.waitForNavigation({ waitUntil: 'networkidle0' })
  await page.evaluate((did, more) => void signIn(did, more), given.did, given.more)
  await left
  await (await page.waitForSelector('input[type=password]', { visible: true })).type(given.password)
  found = { asked: new URL(page.url()).origin, words: given.old === 'ours' ? await page.$$eval('li', (all) => all.map((one) => one.textContent)) : [] }
  const field = 'input[autocomplete=one-time-code]'
  const signInCode = async () => (await page.waitForSelector(field, { visible: true })).type(execFileSync(given.signInCode[0], given.signInCode.slice(1)).toString().trim())
  if (given.old === 'theirs') {
    await button('Sign in')
    if (given.signInCode) {
      await signInCode()
      await button('Confirm')
    }
    await page.waitForFunction(() => /Authorize/.test(document.title))
    // What can lose the account has a box to tick before the button works.
    for (const box of await page.$$('form [role=checkbox], form input[type=checkbox]:not([role=switch])')) await box.evaluate((one) => one.click())
  }
  if (given.old === 'cocoon') {
    await button('Sign in')
    if (given.signInCode) {
      // Here the code's field says of itself that it is one.
      await signInCode()
      await button('Verify')
    }
    await page.waitForSelector('.perms .perm-title')
    found.words = await page.$$eval('.perms .perm-title', (all) => all.map((one) => one.textContent))
  }
  const back = page.waitForFunction((origin) => location.origin === origin && typeof window.move === 'function', {}, new URL(given.page).origin)
  back.catch(() => {})
  if (given.old === 'ours' && given.signInCode) {
    // The same page comes again, with a field more and without the password.
    await button('Allow')
    await signInCode()
    await (await page.$('input[type=password]')).type(given.password)
  }
  await button(given.old === 'theirs' ? 'Authorize' : 'Allow')
  await back
  page.setDefaultTimeout(600_000)
  found = { ...found, ...(await page.evaluate(() => move().catch((error) => ({ error: `${error?.stack ?? error} ${JSON.stringify(error?.cause ?? null)}` })))) }
} catch (error) {
  await page.screenshot({ path: given.picture }).catch(() => {})
  const buttons = await page.$$eval('button', (all) => all.map((one) => one.textContent)).catch(() => [])
  found = { ...found, error: `${error.message}, at ${page.url().slice(0, 80)}, "${await page.title().catch(() => '')}", with the buttons ${buttons.join(', ')}` }
} finally {
  await browser.close()
}
console.log(JSON.stringify({ ...found, complaints }))
