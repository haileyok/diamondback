// Statements in tests of the reference that look inside of it, or at the words of a mail, in the middle of what can be asked of any server. They are left out here, or asked
// from outside instead, and the rest of the test runs as it is. `from` and `to` are the first and the last line of what goes, both included, without the blanks around them. `after` is a line
// somewhere before the first. If one isn't there the run ends, since then the reference has changed.
const MAIL = 'the words of a mail are our own'
const DATABASE = 'it reads a table of the database'
const AGAIN = 'a takedown and its end put out all sessions here, so the owner signs in again (docs/SURFACE.md)'
const signsInAgain = (who, more = '') => `sc.accounts[${who}].accessJwt = (await agent.com.atproto.server.createSession({ identifier: ${who}, password: sc.accounts[${who}].password${more} })).data.accessJwt;`
const OPEN = "const aliceDb = await network.pds.ctx.actorStore.openDb(sc.dids.alice)"

const HTTPS = 'our server asks only https and names, which the way out knows'
const TOKEN = 'the key of an account stays with its server, so the account asks there for a token'

const MINUTE = 'ours tries again by itself after 30 to 60 seconds, and nobody can have it do so before'
const ELSEWHERE = "the same, and there is no token to be had there that is wrong. So somebody signs it whose key isn't with a server"

/** What the answer to an upload says, in the place of what the table has. */
const typeOf = (after) => ({
  file: 'file-uploads.test.ts', why: DATABASE, after, from: 'const found = await aliceDb.db', to: '.executeTakeFirst()', instead: 'const found = res.body.blob as TypedBlobRef',
}) // prettier-ignore

export const CUTS = [
  { file: 'account-migration.test.ts', why: DATABASE, from: 'const progress = await newPds.ctx.accountManager.db.db', to: '})' },
  { file: 'account-migration.test.ts', why: MAIL, from: "expect(mail.html).toContain('We received a request to update your PLC')" },
  { file: 'account.test.ts', why: MAIL, from: "expect(mail.html).toContain('Reset password')" },
  { file: 'account-deletion.test.ts', why: MAIL, from: "expect(mail.html).toContain('To permanently delete your account')" },
  { file: 'account-deletion.test.ts', why: DATABASE, from: ".extend('initialDbContents', { scope: 'file', auto: true }, ({ sc }) =>", to: ')', instead: ".extend('initialDbContents', { scope: 'file' }, ({ sc }) => getDbContents(sc.network.pds.ctx))" },
  { file: 'email-confirmation.test.ts', why: MAIL, from: "expect(mail.html).toContain('Confirm your email')" },
  { file: 'email-confirmation.test.ts', why: MAIL, from: "expect(mail.html).toContain('Update your email')" },
  { file: 'plc-operations.test.ts', why: MAIL, from: "expect(mail.html).toContain('PLC update requested')" },
  { file: 'moderation.test.ts', why: 'it watches what the reference does not look up', from: "using single = vi.spyOn(manager, 'getAccountInvitesCodes')", to: "using inviter = vi.spyOn(manager, 'getInvitedByForAccounts')" },
  { file: 'moderation.test.ts', why: 'the same', from: 'expect(single).not.toHaveBeenCalled()', to: 'expect(inviter).not.toHaveBeenCalled()' },
  { file: 'crud.test.ts', why: DATABASE, from: 'const recordBlobs = await ctx.actorStore.read(', to: 'expect(recordBlobs.at(0)).toBe(uploadedRes.data.blob.ref.toString())', instead: 'expect((await aliceAgent.com.atproto.sync.getBlob({ did: aliceAgent.assertDid, cid: uploadedRes.data.blob.ref.toString() })).data.length).toBe(file.length)' },
  { file: 'sync/subscribe-repos.test.ts', why: "it counts the reference's own listeners", from: "expect(ctx.sequencer.listeners('events').length).toEqual(0)" },
  { file: 'sync/subscribe-repos.test.ts', why: DATABASE, from: 'const seqs = await ctx.sequencer.db.db', to: '.execute()', instead: 'const seqs = await ctx.sequencer.all()' },
  { file: 'plc-operations.test.ts', why: DATABASE, from: 'const lastEvt = await ctx.sequencer.db.db', to: '.executeTakeFirst()', instead: 'const lastEvt = (await ctx.sequencer.all()).at(-1)' },
  { file: 'file-uploads.test.ts', why: DATABASE, from: OPEN, to: 'return aliceDb', instead: 'return undefined as any' },
  { file: 'file-uploads.test.ts', why: DATABASE, after: "it('uploads files', async ({ network, sc, aliceDb, uploads }) => {", from: 'const found = await aliceDb.db', to: 'expect(hasKey).toBeTruthy()' },
  { file: 'file-uploads.test.ts', why: DATABASE, after: "it('after being referenced, the file is moved to permanent storage', async ({", from: 'const found = await aliceDb.db', to: 'expect(found?.tempKey).toBeNull()' },
  { file: 'file-uploads.test.ts', why: DATABASE, after: "it('does not make a blob permanent if referencing failed', async ({", from: 'const found = await aliceDb.db', to: 'expect(hasTemp).toBeTruthy()' },
  { file: 'file-uploads.test.ts', why: DATABASE, from: 'const blob = await aliceDb.db', to: 'expect(blob.tempKey).toEqual(null)' },
  typeOf("it('corrects a bad mimetype', async ({ network, sc, aliceDb }) => {"),
  typeOf("it('handles pngs', async ({ network, sc, aliceDb }) => {"),
  typeOf("it('handles unknown mimetypes', async ({ network, sc, aliceDb }) => {"),
  typeOf("it('handles text', async ({ network, sc, aliceDb }) => {"),
  typeOf("it('handles json', async ({ network, sc, aliceDb }) => {"),
  { file: 'invite-codes.test.ts', why: DATABASE, from: 'const fromDb = await ctx.accountManager.db.db', to: '.execute()', instead: "const fromDb = (await agent.com.atproto.admin.getInviteCodes({ limit: 500 }, { headers: network.pds.adminAuthHeaders() })).data.codes.filter((one) => accounts.includes(one.forAccount)).map((one) => ({ ...one, disabled: Number(one.disabled), availableUses: one.available }))" },
  { file: 'session-and-preferences-contract.test.ts', why: 'our server is known by its name with https, and by no port', from: 'serviceEndpoint: network.pds.url,', instead: 'serviceEndpoint: network.pds.ctx.cfg.service.publicUrl,' },
  { file: 'sync/subscribe-repos.test.ts', why: AGAIN, after: "it('syncs interleaved account events', async ({", from: 'await agent.api.com.atproto.server.activateAccount(undefined, {', instead: `${signsInAgain('alice')} await agent.api.com.atproto.server.activateAccount(undefined, {` },
  { file: '_util.ts', why: "an invite code begins with the server's name", from: "if (str.startsWith('localhost-')) {", instead: "if (/^port[0-9]+-network-dev-/.test(str)) {" },
  { file: 'moderation.test.ts', why: AGAIN, from: 'const attempt2 = agent.api.com.atproto.sync.getBlob(blobParams, {', instead: `${signsInAgain('sc.dids.bob')} const attempt2 = agent.api.com.atproto.sync.getBlob(blobParams, {` },
  { file: 'moderation.test.ts', why: AGAIN, from: 'const res1 = await agent.api.com.atproto.sync.getBlob(blobParams, {', instead: `${signsInAgain('sc.dids.carol', ', allowTakendown: true')} const res1 = await agent.api.com.atproto.sync.getBlob(blobParams, {` },
  { file: 'sync/sync.test.ts', why: AGAIN, from: 'const tryGetRepoOwner = client.call(', instead: `const agent = network.pds.getAgent(); ${signsInAgain('did', ', allowTakendown: true')} const tryGetRepoOwner = client.call(` },
  { file: 'preferences.test.ts', why: 'it keeps preferences of a kind that no method takes', from: 'await network.pds.ctx.actorStore.transact(sc.dids.alice, (store) =>', to: ')' },
  { file: 'preferences.test.ts', why: 'the same', from: 'const otherPrefs = await network.pds.ctx.actorStore.read(', to: "expect(otherPrefs).toEqual([{ $type: 'com.atproto.server.defs#unknown' }])" },
  { file: '_space.ts', why: HTTPS, from: 'return { endpoint: this.url as UriString, token }', instead: "return { endpoint: this.url.replace(/^http:\\/\\/localhost:(\\d+)/, 'https://port$1.network.dev') as UriString, token }" },
  { file: '_space.ts', why: HTTPS, from: 'base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`', instead: 'base = `https://port${(server.address() as AddressInfo).port}.network.dev`' },
  { file: '_space.ts', why: DATABASE, from: 'const row = await actor.pds.ctx.actorStore.read(actor.did, (store) =>', to: 'return !!row', instead: 'return actor.pds.holds(cid)' },
  { file: 'space/auth.test.ts', why: TOKEN, from: 'const { headers } = await createServiceAuthHeaders({', to: '})', instead: 'const { headers } = await iss.pds.serviceAuth(iss, opts.aud ?? bob.did, com.atproto.space.notifyCredentialsRevoked.$lxm)' },
  { file: 'space/sync.test.ts', why: TOKEN, from: 'const { headers } = await createServiceAuthHeaders({', to: '})', instead: 'const { headers } = await signer.pds.serviceAuth(signer, opts.aud ?? spaceHostAud(alice.did), com.atproto.space.notifyRepoUpdate.$lxm)' },
  { file: '_space.ts', why: AGAIN, from: 'await takedown(false)', instead: 'await takedown(false); const again = await actor.client.call(com.atproto.server.createSession, { identifier: actor.did, password: actor.password }); Object.assign(actor.headers, SeedClient.getHeaders(again.accessJwt))' },
  { file: '_space.ts', why: MINUTE, from: 'const { db } = pds.ctx.accountManager.db', to: 'await pds.ctx.spaceNotifications.retryPending()', instead: 'await pds.triesAgain()' },
  { file: 'space/access.test.ts', why: MINUTE, from: "it('retries a write notification through a managing app outage', async ({", instead: "it('retries a write notification through a managing app outage', { timeout: 90_000 }, async ({" },
  { file: 'space/auth.test.ts', why: ELSEWHERE, after: "it('are refused unless issued by the space authority', async ({", from: 'iss: carol.did,', to: 'keypair: await carol.pds.ctx.actorStore.keypair(carol.did),', instead: '...(await carol.pds.someoneWithKey()), sub: space, keyId: key.did() as DidString,' },
  { file: 'space/auth.test.ts', why: ELSEWHERE, after: "it('are refused when addressed to another authority', async ({", from: 'iss: carol.did,', to: 'keypair: await carol.pds.ctx.actorStore.keypair(carol.did),', instead: '...(await carol.pds.someoneWithKey()), sub: space, aud: spaceHostAud(bob.did),' },
  { file: 'space/migration.test.ts', why: 'an app signs in here for these permissions, and our page has to know what the type of the space is', from: ".extend('networkOptions', { scope: 'file' }, { extraPdses: 1 })", instead: ".extend('networkOptions', { scope: 'file' }, { extraPdses: 1, lexiconAuthority: true })" },
  // The reference lets the test in between when it signs the credential, and here it is there while the syncer is asked. Both come after the look at the space and before the registration.
  { file: 'space/registration.test.ts', why: 'nobody is asked for a key here', after: "it('refuses a registration made as the space is deleted', async ({", from: 'await using syncer = await createSyncer()', instead: 'let deleted = false; await using syncer = await createSyncer({ confirmRegistrations: false, respond: async (call) => { if (!deleted) { deleted = true; await deleteSpace(space) } return { status: 200, body: { challenge: (call.body as { challenge?: string }).challenge } } } })' },
  { file: 'space/registration.test.ts', why: 'the same', from: 'const { actorStore } = network.pds.ctx', to: 'using _keypair = vi' },
  { file: 'space/registration.test.ts', why: 'the same', from: ".spyOn(actorStore, 'keypair')", to: '})' },
  // The account is deactivated there and can't write, so the record comes with a file.
  { file: 'space/migration.test.ts', why: DATABASE, from: 'await newAlice.pds.ctx.actorStore.transact(alice.did, async (txn) => {', to: '})', instead: "const stale = ['deleted', 'kept', 'stale'].map((rkey) => ({ collection: TEST_COLLECTION, rkey: rkey as RecordKeyString, bytes: encode(record(TEST_COLLECTION, rkey)) })); const held = new RepoCommit(); for (const one of stale) held.add(one.collection, one.rkey, await cidForCbor(one.bytes)); await importRepo(newAlice, await collect(writeRepoStar(held.toCommit({ space, repo: alice.did, rev: TID.nextStr() }), stale)))" },
  { file: 'space/migration.test.ts', why: DATABASE, from: 'const indexedRevs = async () => {', to: '}', instead: 'const indexedRevs = async () => Object.fromEntries((await newAlice.client.call(com.atproto.space.listRecords, { space, repo: alice.did, excludeValues: true }, { headers: newAlice.headers })).records.map((one) => [one.rkey, null]))' },
  { file: 'space/migration.test.ts', why: 'no method says with which rev a record came', from: 'expect(after.kept).toBe(before.kept)', to: 'expect(after.added).toBe(rev)' },
  { file: 'space/notifications.test.ts', why: DATABASE, from: 'it.beforeEach(async ({ notifying: { hostReply, host, db } }) => {', to: '})' },
  { file: 'space/notifications.test.ts', why: MINUTE, from: "it('delivers the latest state to the authority after a restart', async ({", instead: "it('delivers the latest state to the authority after a restart', { timeout: 90_000 }, async ({" },
  { file: 'space/notifications.test.ts', why: DATABASE, from: 'const queued = () =>', to: 'expect(await queued()).toEqual([])', instead: 'expect(await sc.writers(space, alice)).toEqual([]); await bob.pds.restart(); await bob.pds.triesAgain()' },
] // prettier-ignore

export function cut(file, code) {
  const cuts = CUTS.filter((one) => one.file === file)
  if (!cuts.length) return undefined
  const lines = code.split('\n')
  for (const one of cuts) {
    const at = (text, start) => {
      const found = lines.findIndex((line, number) => number >= start && line.trim() === text)
      if (found < 0) throw new Error(`cuts.mjs: ${file} has no line "${text}" where there should be one`)
      return found
    }
    const first = at(one.from, one.after ? at(one.after, 0) : 0)
    // It ends at a line that is indented as the first, if it is only a bracket.
    const depth = /^\s*/.exec(lines[first])[0]
    const last = !one.to ? first : /^\W+$/.test(one.to) ? lines.findIndex((line, number) => number > first && line === depth + one.to) : at(one.to, first)
    if (last < first) throw new Error(`cuts.mjs: in ${file} "${one.from}" doesn't end`)
    // The lines stay, so that an error names the right one.
    for (let number = first; number <= last; number++) lines[number] = ''
    if (one.instead) lines[first] = one.instead
  }
  return { code: lines.join('\n'), map: null }
}
