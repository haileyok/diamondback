// Runs the reference PDS's own tests against diamondback. See README.md. It needs REFERENCE_TESTS, the checkout, and what setup.mjs says.
import { resolve } from 'node:path'
import { cut } from './cuts.mjs'

const here = import.meta.dirname
const pds = resolve(process.env.REFERENCE_TESTS, 'packages/pds')
const natively = [/\/packages\/.+\/dist\//, /\/packages\/oauth\/oauth-client-browser-example\/server\.js$/]

export default {
  root: pds,
  plugins: [{ name: 'cuts', enforce: 'pre', transform: (code, id) => cut(id.replace(`${pds}/tests/`, ''), code) }],
  test: {
    name: 'diamondback',
    include: ['tests/**/*.test.ts'],

    setupFiles: [resolve(here, 'setup.mjs')],
    server: { deps: { external: natively, inline: [/reference-tests/] } },
    testTimeout: 30_000,
    hookTimeout: 60_000,
    isolate: false,
    update: 'none',
  },
}
