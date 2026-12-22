// Puts diamondback in the place of the reference PDS in the tests' network: TestPds.create of @atproto/dev-env, through which each of them gets its server. The rest of
// that network, the PLC directory, the AppView and the moderation service, stays the reference's.
//
//   REFERENCE_TESTS      a checkout of github.com/bluesky-social/atproto, built
//   DIAMONDBACK_BINARY   the program
//   DIAMONDBACK_TRIES    a folder for its data and its logs. The data goes when a server stops, unless there is DIAMONDBACK_KEEP
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const from = (path) => import(/* @vite-ignore */ pathToFileURL(resolve(process.env.REFERENCE_TESTS, 'packages', path)).href)
const { TestPds } = await from('dev-env/dist/index.js')
if (!TestPds.isDiamondback) {
  const { create } = await import(/* @vite-ignore */ pathToFileURL(resolve(import.meta.dirname, 'server.mjs')).href)
  TestPds.isDiamondback = true
  TestPds.create = create
}
