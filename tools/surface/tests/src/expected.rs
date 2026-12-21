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
const MAY_CHANGE: [(&str, &str, &str, &str); 42] = [
    ("", "", "k/sign k/kem",
        "Only a sign-up writes them, so nobody changes a key that an account has."),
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
    ("com.atproto.repo.uploadBlob", "", "=0:b",
        "The note about the blob, which says no more than its key. `f/` says when it came, and is expected."),
    ("com.atproto.server.createAccount", "0:g", "0:i 0:e a",
        "The note that a DID is on its way to the directory. Only the sign-up's last batch makes an account, and has to expect what it needs."),
    ("com.atproto.server.createAccount", "!p", "0:e",
        "An account without a password has no address, so it doesn't matter whether somebody else has this one."),
    ("com.atproto.server.createAccount", "", "0:d/k 0:d/s",
        "If there was a reserved key, it is expected."),
    ("com.atproto.server.createAccount com.atproto.server.updateEmail", "", "a",
        "Somebody else's: whether an address is free that they had before. It stays so, unless they get it back, and then they write its row, which is expected. And an invite code's owner may be taken down a moment later just as well."),
    ("com.atproto.server.createSession /oauth/authorize /account", "m/factor", "p",
        "If it only mails a code. A new password changes the account's row too, which is expected."),
    ("com.atproto.server.createSession /oauth/authorize /account com.atproto.server.refreshSession com.atproto.server.deleteAccount", "", "j =j",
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
    ("com.atproto.admin.disableInviteCodes", "+0:i", "0:i 0:i*",
        "Each code that goes is expected. A new one that comes meanwhile is the operator's own, as if it came a moment later, and none that is off gets on again."),
    ("com.atproto.server.revokeAppPassword", "", "q*",
        "If a row can't be read, all of them go."),
    ("com.atproto.server.reserveSigningKey com.atproto.server.reserveKemKey", "", "0:d/t*",
        "The oldest ones, which go. Whoever adds one changes the count, which is expected."),
    ("/oauth/authorize", "m/factor", "0:o/q",
        "If it mails a code, or uses one up and lets nobody in. Otherwise it is expected."),
    ("/oauth/token", "", "0:o/q",
        "What was allowed. If it lets the app in, that is expected, and if the code was used before the grant goes."),
    ("/oauth/token", "", "o/g*",
        "Those that ended go, and the oldest if there are too many. Of two at once, both may find room for the last."),
    ("/account /account/end", "", "o/g* o/w* 0:o/q",
        "The list on the page, which is as old as the page. The one that is to end is expected."),
    ("/oauth/authorize", "", "o/w*",
        "Those that no app came for in time, which go. Whoever lets in another one at this moment removes the same."),
    ("/oauth/token", "", "0:o/a =0:o/a",
        "For how long the app is in use here. Any of its people may move that at the same moment, and if the earlier end wins, strangers can make us forget its metadata sooner, until the next refresh."),
];

/// How a row is called above.
fn kind(owner: u32, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key);
    let mut parts = key.split('/');
    let first = parts.next().unwrap_or("");
    let kind = match first {
        "d" | "k" | "m" | "o" => format!("{first}/{}", parts.next().unwrap_or("")),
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
