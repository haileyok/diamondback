//! What a batch rests on without expecting it.
//!
//! A handler reads rows and then writes. If somebody else changes one of them in between, the store takes the batch all the same, unless the batch says that it expects the
//! row as it was. A handler that forgets one works in every test but one that lets somebody else in at just that moment. So the store that the tests have keeps what each run
//! has looked at, and here each batch is compared with that, in every test.

use std::collections::BTreeSet;
use store::Taken;

/// What may change meanwhile, and why nothing bad comes of that: the methods (none: all), when it is so (none: always), what the batch has read, and the reason. `0:` is a row of the
/// server's own and not of an account's, `*` are all rows that begin so, and `=` is one that the batch writes too. That is often no more than `Found::write`, which looks whether the batch
/// changes anything. When it is so: if the batch writes one of these rows, or with a `+` if it expects one, or with a `*` if somebody has looked for all that begin so. With a `!`: if it doesn't.
const MAY_CHANGE: &[(&str, &str, &str, &str)] = &[
    ("com.atproto.admin.updateAccountSigningKey com.atproto.identity.submitPlcOperation com.atproto.server.activateAccount com.atproto.admin.updateSubjectStatus /operator/identity", "", "0:d/s 0:d/k",
        "A key that was reserved for the account, if the document names it. One that is reserved right now can't be in the document already. And one that goes for want of room is in the account's own row by then, or in hand."),
    ("/operator/identities /operator/identities/stop /operator/identities/go-on", "", "0:k/h",
        "The names that this server has had, for the answer alone."),
    ("com.atproto.repo.uploadBlob com.atproto.server.createAccount com.atproto.admin.updateSubjectStatus", "", "k/sign",
        "Whether a token was signed with the key that only we have. If the account gets another one right after that, it was a good token still."),
    ("", "", "g",
        "Whether the account is an agent's. Only the batch that makes an account writes that."),
    ("", "", "0:h",
        "Which account a name leads to. That account's own row says it too, and is expected if anything is written there. Whoever takes a name expects it."),
    ("com.atproto.server.createSession /oauth/authorize com.atproto.server.requestPasswordReset", "", "0:e",
        "The same for an address. Whoever changes one or deletes an account expects its row, also if it seems to be nobody's: the server's rows may be older than the account's."),
    ("com.atproto.admin.updateSubjectStatus", "", "a",
        "For a record or a blob, whose own row is expected. The account only has to be there, and the store takes nothing for one that isn't."),
    ("com.atproto.repo.createRecord com.atproto.repo.putRecord com.atproto.repo.deleteRecord com.atproto.repo.applyWrites", "", "x* l*",
        "Only commits change them, and of two commits at once the store takes one."),
    ("com.atproto.repo.createRecord com.atproto.repo.putRecord com.atproto.repo.applyWrites com.atproto.repo.uploadBlob com.atproto.repo.importRepo", "b", "f*",
        "To add up once what all blobs take, for `b/`. Whatever changes that writes `b/` too, which is expected."),
    ("com.atproto.repo.importRepo", "", "f x*",
        "How much would go with the old records. Those that do go are expected."),
    ("com.atproto.repo.uploadBlob", "f*", "x*",
        "The same. Only those count that a record names, or that wait for one."),
    ("com.atproto.repo.uploadBlob", "0:b +x", "x*",
        "Whether a record names it. If one does and the blob is new here, that is expected. Otherwise a commit that is the first to name it or the last writes `f/`, which is expected. An import doesn't if there is no such row yet, and then `staged` finds out when the blob's time is over."),
    ("com.atproto.repo.uploadBlob", "", "q o/g",
        "Whether the app password or the grant that others were uploaded with is still there. If one ends meanwhile, there was more room than this knew."),
    ("com.atproto.repo.importRepo", "", "i",
        "Whether an upload in pieces waits, which a file that comes at once ends. If one begins right after that, it looks at each piece for how much the account has by then, and one that is over is no matter. The end of one that comes in pieces expects it."),
    ("com.atproto.repo.importRepo /imports/", "+i", "=0:c",
        "The note when an upload in pieces ends, which says no more than its key. `i/u` says that too, and is expected."),
    ("com.atproto.repo.importRepo", "+i", "k/sign",
        "If a file that came in pieces was refused at its end, for the answer alone, which is written down. One that is taken expects it as any import does."),
    ("com.atproto.repo.uploadBlob", "", "=0:b",
        "The note about the blob, which says no more than its key. `f/` says when it came, and is expected."),
    ("com.atproto.server.createAccount", "0:g", "0:i 0:e a",
        "The note that a DID is on its way to the directory. Only the sign-up's last batch makes an account, and has to expect what it needs."),
    ("at.hailey.cocoon.createAgent", "0:g", "a k/sign x* l* f b q o/g",
        "The same, and nothing of the principal's changes with it."),
    ("at.hailey.cocoon.createAgent", "", "x* l*",
        "As for any commit."),
    ("com.atproto.server.createAccount", "!p", "0:e",
        "An account without a password has no address, so it doesn't matter whether somebody else has this one."),
    ("com.atproto.server.createAccount", "", "0:d/k 0:d/s",
        "If there was a reserved key, it is expected."),
    ("com.atproto.server.createAccount com.atproto.server.updateEmail", "", "a",
        "Somebody else's: whether an address is free that they had before. It stays so, unless they get it back, and then they write its row, which is expected. And an invite code's owner may be taken down a moment later just as well."),
    ("com.atproto.server.createSession /oauth/authorize /account /account/yubikeys", "m/factor", "p y",
        "If it only mails a code. A new password and the first YubiKey change the account's row too, which is expected."),
    ("com.atproto.server.createSession /oauth/authorize /account /account/yubikeys com.atproto.server.refreshSession com.atproto.server.deleteAccount", "", "j =j",
        "Of two who sign in at once from two networks, one may be a stranger until the next time."),
    ("com.atproto.server.createSession /oauth/authorize /account", "", "w*",
        "Which one was right. That is expected, or `q` isn't fine. A new one changes the account's row too, which is expected."),
    ("com.atproto.server.createSession com.atproto.server.refreshSession", "+w", "q =q",
        "Whoever removes it removes the app password, and that is expected. Only if another one's row can't be read all of them go, and then the program has to refresh."),
    ("com.atproto.server.createSession com.atproto.server.refreshSession", "", "s*",
        "Some that ran out or belong to an old password, which go. Neither ever gets good again."),
    ("com.atproto.server.refreshSession", "", "p",
        "Only for the networks."),
    ("com.atproto.server.refreshSession", "+s", "s =s",
        "The next session, which may be there already. The one that it comes from is expected, and says which it is."),
    ("com.atproto.server.deleteSession", "", "a =s",
        "It is to go, whatever has become of it."),
    ("com.atproto.server.createAppPassword", "", "w*",
        "How many there are. Whoever makes one changes the account's row too, which is expected."),
    ("com.atproto.server.requestPasswordReset", "", "m/reset* w*",
        "Codes that are too old, which go, and how many app passwords there are, for the text of the mail."),
    ("com.atproto.server.resetPassword", "", "m/reset* w* q* =0:r",
        "All go. Whoever makes a code or an app password changes the account's row too, which is expected."),
    ("com.atproto.server.updateEmail", "", "m/*",
        "All go. A code that comes meanwhile was for the old address and is good for nothing."),
    ("com.atproto.server.updateEmail", "", "=0:r =0:y",
        "They go with a code that is expected, or are written with a change of the account's row, which is expected."),
    ("com.atproto.server.deleteAccount", "", "m/delete",
        "It goes with the account."),
    ("com.atproto.server.deleteAccount com.atproto.admin.deleteAccount", "+a", "f* m/reset*",
        "All go with the account. Whoever makes a code for a new password or uploads something new changes a row that is expected. If a blob that waits is uploaded once more, a note is left, which goes when its time is over."),
    ("com.atproto.admin.updateAccountEmail", "+a", "m/*",
        "All go. Whoever makes one for a new password changes the account's row too, which is expected. Any other that comes meanwhile was for the address that the account had. At another one it is good for nothing. At the same one it counts, but whoever has a session and reads that mailbox could get as far a moment later."),
    ("com.atproto.admin.updateAccountEmail", "+a", "a",
        "Somebody else's, who had the address before: whether it is free. It stays so, unless they take it back, and whoever takes an address writes its row, which is expected. So is the account's own."),
    ("com.atproto.admin.updateAccountPassword", "+a", "m/reset* w*",
        "All go. Whoever makes a code for a new password or an app password changes the account's row too, which is expected."),
    ("/account/yubikeys/add /account/yubikeys/remove /operator/yubikeys/remove", "a", "m/*",
        "All go. Whoever makes one for a new password changes the account's row too, which is expected. Any other that comes meanwhile was asked for with a session that ends right here."),
    ("com.atproto.admin.deleteAccount", "", "0:h* 0:e*",
        "Which names lead to an account that is shut and whose own row can't be read. Nobody changes them as long as that is so, and the address that goes is expected."),
    ("com.atproto.admin.disableInviteCodes", "+0:i", "0:i 0:i*",
        "Each code that goes is expected. A new one that comes meanwhile is the operator's own, as if it came a moment later, and none that is off gets on again."),
    ("com.atproto.server.revokeAppPassword", "", "q*",
        "If a row can't be read, all of them go."),
    ("com.atproto.server.reserveSigningKey com.atproto.server.reserveKemKey", "", "0:d/t*",
        "The oldest ones, which go. Whoever adds one changes the count, which is expected."),
    ("/oauth/authorize", "m/factor", "0:o/q",
        "If it mails a code, or uses one up and lets nobody in. Otherwise it is expected."),
    ("/oauth/authorize", "m/factor", "a",
        "Somebody else's: the handle that the page has for a DID whose spaces the app names. It is as old as the page. Whoever signs in has their own row expected."),
    ("/oauth/token", "", "0:o/q",
        "What was allowed. If it lets the app in, that is expected, and if the code was used before the grant goes."),
    ("/oauth/token", "", "o/g*",
        "Those that ended go, and the oldest if there are too many. Of two at once, both may find room for the last."),
    ("/account/yubikeys /account/yubikeys/add /account/yubikeys/remove", "", "w*",
        "How many app passwords there are, for the text of the page."),
    ("/account /account/end", "", "o/g* o/w* 0:o/q",
        "The list on the page, which is as old as the page. The one that is to end is expected."),
    ("/oauth/authorize", "", "o/w*",
        "Those that no app came for in time, which go. Whoever lets in another one at this moment removes the same."),
    ("/oauth/token", "", "0:o/a =0:o/a",
        "For how long the app is in use here. Any of its people may move that at the same moment, and if the earlier end wins, strangers can make us forget its metadata sooner, until the next refresh."),
    ("", "+z/a", "z/s z/p =z/p z/m =z/m z/m* z/w =z/w z/n =z/n z/n* z/c*",
        "What the authority of a space keeps. Whoever changes any of it writes `z/a`, which is expected."),
    ("com.atproto.space.createRecord com.atproto.space.putRecord com.atproto.space.deleteRecord com.atproto.space.applyWrites com.atproto.space.clearRecords com.atproto.space.importRepo", "", "a z/s z/p z/a z/m",
        "Those of the space's authority, if it is somebody else. If its rows let the writer count, `z/a` is expected. If they don't, nothing is written there, and it's as if the write had come a moment earlier. The account's own row only says whether syncers hear of it now."),
    ("com.atproto.memberspace.putMembers com.atproto.memberspace.removeMembers com.atproto.space.updateSpace", "+z/a", "z/r",
        "Whether the space's rows are published in its authority's repository, by a record there. Nobody writes such a record but these methods, and they write `z/a`, which is expected."),
    ("", "+z/h", "z/r =z/r z/r* z/o* =z/o z/b*",
        "What is in a repository in a space. Every write there writes `z/h`, which is expected."),
    ("com.atproto.space.authorizeSpaceSync com.atproto.space.notifyRepoUpdate com.atproto.space.notifyCredentialsRevoked", "", "a",
        "Whether the account is here and in use, for somebody who has nothing to do with it. It's as if they had come a moment earlier."),
    ("com.atproto.space.importRepo", "+z/g", "z/a",
        "Whether the space is still there, before each part. The last part expects it."),
    ("internal.pds.prepareSpacesMigration internal.pds.completeSpacesMigration internal.pds.checkSpacesMigration", "", "k/sign k/kem k/seen =k/seen",
        "What the operator hears is as it was a moment before. If the account gets another key just then, the note is about the one from before, and counts for nothing."),
    ("com.atproto.space.notifyCredentialsRevoked", "", "z/s",
        "Whether the account has anything in the space. If not, a write there at this moment comes before anybody has heard of the revocation."),
    ("com.atproto.space.importRepo", "", "z/g",
        "How far this import is. Nobody writes the row but the import itself and the sweep, once its time is over, and each part expects the one of the part before."),
    ("com.atproto.repo.uploadBlob", "", "z/g",
        "Whether a repository in a space that names it still counts. If that ends meanwhile, it's as if the upload had come a moment earlier: the blob goes with the repository."),
    ("", "+z/h", "z/t =z/t",
        "What the space's host hasn't heard yet, if there is nothing. Only a write in this repository adds that, and if there is something it is expected."),
    ("", "+z/t +z/y", "a",
        "Whose message it is, and whether that account is in use. Its deletion takes the row, which is expected. If it is turned off meanwhile, it's as if that had come a moment later."),
    ("", "+z/t", "z/s z/p z/a z/m",
        "Those of a space whose authority is here. If they let the write count, `z/a` is expected. If not, it's as if this had come a moment earlier."),
    ("", "+z/y", "z/s z/n",
        "Whether it is still so. If it is, the next try looks again, or the syncer has heard it a moment before it changed. If it isn't, the space's row is expected."),
    ("", "0:z/d", "0:z/d* =0:z/d",
        "The notes about a message whose row is gone, which go. Whoever writes such a row again makes a note of its own."),
    ("com.atproto.space.authorizeSpaceSync", "", "k/sign",
        "The key that has signed the question to the managing app or the syncer. They have answered by then, whatever comes after."),
    ("", "+z/t +z/y", "k/sign",
        "The same for what a space's host or a syncer is told. If the account got another key just before that, they refuse it, and the next try has the new one."),
    ("", "+f", "z/u z/u* =z/u x*",
        "Whether somebody else names a blob, in public or in a space. Whoever is the first on their side to name it, or the last, writes `f`, which is expected."),
];

/// How a row is called above.
fn kind(owner: u32, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key);
    let mut parts = key.split('/');
    let first = parts.next().unwrap_or("");
    let kind = match first {
        "d" | "k" | "m" | "o" | "z" => format!("{first}/{}", parts.next().unwrap_or("")),
        _ => first.to_string(),
    };
    if owner == 0 { format!("0:{kind}") } else { kind }
}

/// Fails for each that nobody has thought about.
pub fn check(method: &str, batches: &[Taken]) {
    for batch in batches {
        let written = batch.written.iter().map(|(owner, key)| kind(*owner, key));
        let expected = batch.expected.iter().map(|(owner, key)| format!("+{}", kind(*owner, key)));
        let looked = batch.unexpected.iter().filter(|row| row.2).map(|(owner, key, _)| format!("{}*", kind(*owner, key)));
        let does: BTreeSet<String> = written.chain(expected).chain(looked).collect();
        let has = |list: &str, one: &str| list.is_empty() || list.split(' ').any(|other| other == one);
        for (owner, key, is_scan) in &batch.unexpected {
            let is_written = batch.written.contains(&(*owner, key.clone()));
            let kind = format!("{}{}{}", if is_written { "=" } else { "" }, kind(*owner, key), if *is_scan { "*" } else { "" });
            let is_so = |when: &str| when.is_empty() || when.split(' ').any(|row| row.strip_prefix('!').map_or(does.contains(row), |row| !does.contains(row)));
            let is_fine = MAY_CHANGE.iter().any(|(methods, when, kinds, _)| has(methods, method) && is_so(when) && has(kinds, &kind));
            assert!(is_fine, "{method} has read {:?} of {owner}, writes something, and doesn't expect that row to be as it was. Somebody may change it in between. \
                So put it into the batch's `expect`, or `{kind}` into tests/src/expected.rs with the reason why nothing comes of that", String::from_utf8_lossy(key));
        }
    }
}
