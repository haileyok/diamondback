// The document that the reference's provider makes of itself for https://pds.test. Writes metadata.json.
//
//   node metadata.mjs REFERENCE > metadata.json
//
// REFERENCE is a built checkout of bluesky-social/atproto at 941254a, which is only read.
import { join } from 'node:path'

const { buildMetadata } = await import(join(process.argv[2], 'packages/oauth/oauth-provider/dist/metadata/build-metadata.js'))
console.log(JSON.stringify(buildMetadata('https://pds.test', { protected_resources: ['https://pds.test'] }), null, 1))
