// The page of moover.mjs: PDS MOOver's own code (https://tangled.org/baileytownsend.dev/pds-moover), called in the order in which its web page does it
// (web-ui/src/routes/moover/[[pds]]). `moover` and `web-ui` are found in the checkout by moover.mjs.
import { Migrator, setEndpoints } from 'moover/main'
import { MIGRATION_REQUIRED_SCOPE, MIGRATION_SCOPE, hasScopes } from 'web-ui/oauth/scopes'
import { buildClientMetadata } from 'web-ui/oauth/clientMetadata'
import { BrowserOAuthClient } from '@atproto/oauth-client-browser'

type Given = { plc: string; appview: string; newUrl: string; newHandle: string; newEmail: string; newPassword: string; inviteCode: string | null }

const page = window as any

const given = (): Given => JSON.parse(sessionStorage.getItem('given')!)
// This network has an AppView of its own.
const inThisNetwork = (scope: string) => scope.replaceAll('did:web:api.bsky.app', given().appview)

async function client() {
  setEndpoints({ plcDirectoryUrl: given().plc })
  const clientMetadata = buildClientMetadata(location.origin) as any
  clientMetadata.scope = inThisNetwork(clientMetadata.scope)
  // Nobody signs in by a handle here, so nobody looks one up.
  return new BrowserOAuthClient({ clientMetadata, handleResolver: given().plc, plcDirectoryUrl: given().plc, responseMode: 'query' })
}

page.signIn = async (did: string, more: Given) => {
  sessionStorage.setItem('given', JSON.stringify(more))
  await (await client()).signInRedirect(did, { scope: inThisNetwork(MIGRATION_SCOPE) })
}

page.move = async () => {
  const { newUrl: newPdsUrl, newHandle, newEmail, newPassword, inviteCode } = given()
  const said: string[] = []
  const found = await (await client()).init()
  if (!found) throw new Error('nobody has signed in')
  const { scope } = await found.session.getTokenInfo()
  const has = hasScopes(scope, inThisNetwork(MIGRATION_REQUIRED_SCOPE))
  const migrator = new Migrator()
  migrator.useOldSession(found.session)
  const domains = (await migrator.describeOldPds()).handleDomains
  const spaces = await migrator.probeSpacesAccess()
  const account = await migrator.getOldAccountInfo()
  const { needsDestinationToken } = await migrator.loginPreflight({ newPdsUrl, newPassword })
  await migrator.migrate({ newPdsUrl, newEmail, newHandle, newPassword, inviteCode, statusUpdateHandler: (status) => said.push(status) })
  // The keys that its editor has ticked at first: the new server's, and those of the owner's own.
  const keys = await migrator.getRotationKeyContext()
  const own = keys.oldDocKeys.filter((key) => !keys.oldPdsKeys?.includes(key) && !keys.newPdsKeys.includes(key))
  await migrator.signPlcOperation(await page.code(), [...own, ...keys.newPdsKeys])
  const left = await migrator.countBlobsLeftBehind()
  const old = left ? 'not tried' : await migrator.tryDeactivateOldAccount()
  return { scope, has, domains, spaces: spaces.access, account, needsDestinationToken, said, missing: migrator.missingBlobs, left, old }
}
