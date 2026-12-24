#!/usr/bin/env python3
"""The same as mutants.py for YubiKeys (crates/server/src/yubikeys.rt): plants one mistake at a time, and shows which test in tools/surface/tests/src/yubikeys.rs notices.

    touches.py [NAME..]      all, or those whose name or file has one of these in it

What `crates/factor` decides is proved, and tools/data/planted/factor.py has the mistakes for that. These are in what is around it: the facts, what is written down, and the pages.
"""

import sys

import mutants

YUBIKEYS, SESSION, RESETS = "crates/server/src/yubikeys.rt", "crates/server/src/session.rt", "crates/server/src/resets.rt"
PAGES, PAGE, LIST, OAUTH = "crates/server/src/oauth/touches.rt", "crates/server/src/oauth/page.rt", "crates/server/src/oauth/list.rt", "crates/server/src/oauth.rt"
AUTHORIZE = "crates/server/src/oauth/authorize.rt"
ACCOUNT = "crates/server/src/account.rt"
ROWS, RESTORED = "crates/server/src/rows.rt", "crates/server/src/restored.rt"

# name, file, and pairs of what is there and what is there instead
MUTANTS = [
    ("nobody looks for keys", YUBIKEYS, "        Password::Main => of(found)?,\n        Password::App | Password::Wrong => Vec::new(),", "        _ => Vec::new(),"),
    ("a stranger hears of a damaged row", YUBIKEYS, "        Password::Main => of(found)?,\n        Password::App | Password::Wrong => Vec::new(),", "        _ => of(found)?,"),
    ("a row that can't be read is none", YUBIKEYS, "            _ => Err(lost()),\n", "            _ => Ok(Vec::new()),\n"),
    ("a mark without a row is nothing", YUBIKEYS, "        None if is_marked(found)? => Err(lost()),\n", ""),
    ("without the setting the password is enough", YUBIKEYS, "        is_set: turn.server.config.yubico.is_some(),\n        is_locked", "        is_set: true,\n        is_locked", "        Password::Main => of(found)?,", "        Password::Main if turn.server.config.yubico.is_some() => of(found)?,\n        Password::Main => Vec::new(),"),
    ("nobody counts wrong codes", YUBIKEYS, "    turn.drawn(\"a wrong touch\", || vec![server.limits.may_learn(&name, false, WINDOW, now) as u8]);", "    let _ = (server, name, now);"),
    ("wrong codes lock nobody out", YUBIKEYS, "is_locked: !keys.is_empty() && is_locked(turn, found)", "is_locked: false"),
    ("a stranger locks the owner out", YUBIKEYS, 'format!("a touch for {} from {}", by_password(found.number, found.account.epoch), turn.client)', 'format!("a touch for {}", by_password(found.number, found.account.epoch))'),
    ("no answer is a wrong code", YUBIKEYS, "    if let Outcome::Wrong | Outcome::Used = outcome {", "    if let Outcome::Wrong | Outcome::Used | Outcome::Silent = outcome {"),
    ("a nonce that is always the same", YUBIKEYS, 'hex_encode(&turn.draw("a nonce for Yubico", 16))', '"0123456789abcdef".to_string()'),
    ("a field may be there twice", YUBIKEYS, " || said.insert(name, value).is_some()", " || said.insert(name, value).is_some_and(|_| false)"),
    ("a value may have a & in it", YUBIKEYS, "line.contains('&') || ", ""),
    ("a code with any letters", YUBIKEYS, " if otp.iter().all(|letter| MODHEX.contains(letter))", ""),
    ("capitals are another code", YUBIKEYS, "|letter: u8| letter.to_ascii_lowercase()", "|letter: u8| letter"),
    ("a use isn't written down", SESSION, "    yubikeys::spend(&found, &pass, &mut batch)?;\n", ""),
    ("a use is written down as it was", YUBIKEYS, "        key.last = factor::spend(key.known(), spent).last;\n", "        let _ = (&key, spent);\n"),
    ("a key that comes meanwhile doesn't matter", SESSION, "    batch.expect.push((found.number, rows::YUBIKEYS.to_vec(), found.version()));\n", ""),
    ("whoever has a key gets a mail", SESSION, " && pass.spent().is_none() && ", " && "),
    ("the reason is a wrong password", SESSION, "        return Ok(Entry::Touch(why));\n", "        let _ = why;\n        return Err(refused().into());\n"),
    ("a password row that doesn't say that there are keys", YUBIKEYS, "if has_keys { [rows::TOUCHED, bare].concat() } else { bare.to_vec() }", "if has_keys && bare.is_empty() { Vec::new() } else { bare.to_vec() }"),
    ("a new password forgets the keys", RESETS, "yubikeys::are_there(found)?", "false"),
    ("a new password takes the keys away", RESETS, "    let mut account = Account { epoch", "    batch.meta.push((found.number, rows::YUBIKEYS.to_vec(), None));\n    let mut account = Account { epoch"),
    ("a deleted account stays on the operator's list", YUBIKEYS, "    batch.meta.push((0, rows::with_yubikeys_key(account), None));\n", "    let _ = (account, batch);\n"),
    ("the operator can't mend a damaged row", YUBIKEYS, "    let mut left = Vec::new();\n    if let Some(id) = id {\n        left = of(&found)?;", "    let mut left = of(&found)?;\n    left.retain(|_| id.is_some());\n    if let Some(id) = id {"),
    ("the operator doesn't see a damaged row", YUBIKEYS, "    let is_lost = row.is_none() && are_there(found)?;", "    let is_lost = false;"),
    ("what an older program let in goes on", YUBIKEYS, "    let before = if !stored.starts_with(rows::TOUCHED) {", "    let before = if false && !stored.starts_with(rows::TOUCHED) {"),
    ("an app password from an older program goes on", YUBIKEYS, "        None | Some(Before::Data) => 0,", "        None | Some(Before::Data | Before::Password) => 0,"),
    ("the mark doesn't come back", YUBIKEYS, "    batch.meta.push((number, rows::PASSWORD.to_vec(), Some(password_row(&stored, true))));\n", ""),
    ("each start ends everything", YUBIKEYS, "        went_back(server, &account, seen, now)\n    };", "        Some(Before::Password)\n    };"),
    ("a mailed code goes on", YUBIKEYS, "    mail::forget_all(found, batch)?;\n", ""),
    ("a key that the operator removes ends nothing", YUBIKEYS, "    let account = end_what_began(turn.server, &found, turn.now, &mut batch)?;\n", "    let account = &found.account;\n"),
    ("a stranger has us ask Yubico", "crates/server/src/turn.rt", "            None if !question.is_touch && yubikeys::is_theirs(&question.url) => Ok(Err(Failure::Unreachable)),\n", ""),
    ("a service at Yubico's", "crates/server/src/proxy.rt", " && !is_ours_alone", " && (true || is_ours_alone)"),
    ("Yubico's host in capitals", YUBIKEYS, ".trim_end_matches('.').to_ascii_lowercase()", ".trim_end_matches('.').to_string()"),
    ("anybody may remove keys", "crates/server/src/route.rt", 'post("/operator/yubikeys/remove", Auth::Admin', 'post("/operator/yubikeys/remove", Auth::None'),
    # ---- Data that go back, and data that can't be read
    ("an epoch comes round again", ROWS, "    if epoch < now { now } else {", "    if false && epoch < now { now } else if epoch < u64::MAX { epoch + 1 } else {"),
    ("an epoch stays if the clock does", ROWS, "    if epoch < now { now } else {", "    if epoch < now { now } else if epoch < u64::MAX { epoch } else {"),
    ("two lines begin alike if a clock was ahead", ROWS, "epoch.saturating_add(1 + now % (1 << 32))", "epoch.saturating_add(1)"),
    ("two ways back to one copy give the same epoch", RESTORED, "    rows::next_epoch(epoch.saturating_add(1000).max(restore.at_ms), clock::now_ms())", "    epoch.saturating_add(1000).max(restore.at_ms)"),
    ("a new account has the epoch of another line", "crates/server/src/signup.rt", "if is_brought || !turn.server.restores.is_empty()", "if is_brought"),
    ("a restore ends no session", RESTORED, "let next = Account { epoch: ended(account.epoch, restore), ..account.clone() };\n            let", "let next = account.clone();\n            let"),
    ("a restore leaves mailed codes", RESTORED, "if mail::forget_all(&found, &mut batch).is_err() {", "if false {"),
    ("each way back ends app passwords", RESTORED, "if ends_apps && apps::clear", "if apps::clear"),
    ("no way back ends app passwords", RESTORED, "if ends_apps && apps::clear", "if false && ends_apps && apps::clear"),
    ("an account that can't be read is let be", YUBIKEYS, "                    server.shut.lock().unwrap().insert(number);\n", ""),
    ("an account without its keys is let be", YUBIKEYS, "    row(&view, rows::YUBIKEYS)?;\n", ""),
    ("an account without its password is let be", YUBIKEYS, "    let stored: Vec<u8> = row(&view, rows::PASSWORD)?;", "    let Ok(stored) = row(&view, rows::PASSWORD) else { return Ok(()) };\n    let stored: Vec<u8> = stored;"),
    ("an older program's epoch counts as ours", YUBIKEYS, "looked.is_none() && seen.is_some_and(", "false && seen.is_some_and("),
    ("an update signs those with keys out", YUBIKEYS, "seen.is_some_and(|seen| seen != epoch)", "seen != Some(epoch)"),
    ("an ordinary write by an older program ends all", YUBIKEYS, "seen.is_some_and(|seen| seen != epoch)", "seen.is_some()"),
    ("an older program's way back ends nothing", YUBIKEYS, "!restore.raises && restore.to", "false && restore.to"),
    ("our own way back ends too much", YUBIKEYS, "!restore.raises && restore.to", "restore.to"),
    ("a way back ends sessions at each start", YUBIKEYS, "restore.to > account.looked.unwrap_or(0)", "restore.to > account.looked.unwrap_or(0).min(0)"),
    ("app passwords stay though nobody knows who made them", YUBIKEYS, "        (false, None) => Some(Before::Unseen),", "        (false, None) => Some(Before::Data),"),
    ("app passwords end though nobody can have made one", YUBIKEYS, "        (false, Some(_)) => Some(Before::Data),", "        (false, Some(_)) => Some(Before::Unseen),"),
    ("app passwords end though the row is as it was", YUBIKEYS, "        return Some(Before::Data);\n", "        return Some(if seen.is_some() { Before::Data } else { Before::Unseen });\n"),
    ("a way back from before the epoch ends all", YUBIKEYS, "account.epoch >= last && ", "account.epoch >= last && false && "),
    ("an epoch that is ahead counts as one from after the way back", YUBIKEYS, " && account.epoch <= now;", " && (true || account.epoch <= now);"),
    ("what a program in the middle hides goes on", YUBIKEYS, "        (true, None) => Some(Before::Apps(from)),", "        (true, None) => Some(Before::Apps(from)).filter(|_| false),"),
    ("an app password from between the data and the way back goes on", YUBIKEYS, "restore.of_ms.min(restore.at_ms)", "restore.at_ms"),
    ("older app passwords end too", YUBIKEYS, "apps::clear_between(&found, from, epoch,", "apps::clear_between(&found, from.min(0), epoch,"),
    ("newer app passwords end too", YUBIKEYS, "apps::clear_between(&found, from, epoch,", "apps::clear_between(&found, from, epoch.max(u64::MAX),"),
    ("one that was looked at isn't noted", YUBIKEYS, "    batch.meta.push((0, rows::with_yubikeys_key(number), Some(rows::looked_at(account.epoch))));\n", "    let _ = account;\n"),
    ("the list has the epoch from before", PAGES, "    yubikeys::put(found, keys.to_vec(), account.epoch, batch)?;\n", "    yubikeys::put(found, keys.to_vec(), found.account.epoch, batch)?;\n"),
    ("the operator's removal notes the epoch from before", YUBIKEYS, "    put(&found, left, account.epoch, &mut batch)?;", "    let _ = account;\n    put(&found, left, found.account.epoch, &mut batch)?;"),
    ("a new epoch isn't noted at the start", YUBIKEYS, "    if before.is_none() && seen == Some(epoch) && looked.is_some() {", "    if before.is_none() && seen.is_some() && looked.is_some() {"),
    ("a shut account can't be deleted", ACCOUNT, "    if !turn.server.is_shut(number) {\n        return Ok(read", "    is_open(turn, number)?;\n    if !turn.server.is_shut(number) {\n        return Ok(read"),
    ("a deleted account that couldn't be read keeps its names", ACCOUNT, "        None => restored::unread(turn, number)?,", "        None => restored::unread(turn, 0)?,"),
    ("others hear at once of a shut account that goes", "crates/server/src/deletion.rt", "        } else if is_shut {\n", "        } else if false && is_shut {\n"),
    ("others hear nothing of a whole account that goes", "crates/server/src/deletion.rt", "        } else if is_shut {\n", "        } else if is_shut || true {\n"),
    ("one that can't be read ends each list", ACCOUNT, "        Err(Stop::Fault(_)) => {\n            if turn", "        Err(Stop::Fault(_)) if false => {\n            if turn"),
    ("a shut account ends the list of infos", "crates/server/src/admin.rt", "let Some(found) = account::listed(turn, did)? else { continue };", "let Some(found) = account::find(turn, did)? else { continue };"),
    ("one that can't be read hides all from the operator", YUBIKEYS, "            Err(Stop::Fault(_)) => all.push(unread(\"unreadable\")),\n", ""),
    ("a shut account opens for a session", ACCOUNT, "    if turn.server.is_shut(number) {", "    if false && turn.server.is_shut(number) {"),
    ("a shut account opens for an app", "crates/server/src/oauth/grants.rt", "    account::is_open(turn, account)?;\n    match turn.view(account) {\n        Some(view) => find_any_in", "    match turn.view(account) {\n        Some(view) => find_any_in"),
    ("one shut account hides all from the operator", YUBIKEYS, "        if turn.server.is_shut(*number) {", "        if false && turn.server.is_shut(*number) {"),
    ("one shut account ends the list of all", "crates/server/src/sync.rt", "let Some(found) = account::listed(turn, &did)? else { continue };\n            let cursor", "let Some(found) = account::find(turn, &did)? else { continue };\n            let cursor"),
    # ---- The pages
    ("the page doesn't say that this is the last key", PAGE, "        if keys.len() == 1 {\n            page = page.raw(\"<p class", "        if false {\n            page = page.raw(\"<p class"),
    ("an address that is a tag", PAGE, 'address of this account is <strong>").text(email)', 'address of this account is <strong>").raw(Box::leak(email.to_string().into_boxed_str()))'),
    ("the page doesn't say that it needs a touch", AUTHORIZE, "why.status(), Asks::Touch,", "why.status(), Asks::Password,"),
    ("the list of apps doesn't take a touch", LIST, "code: asked.1.as_deref()", "code: None"),
    ("a key ends nothing", YUBIKEYS, "epoch: rows::next_epoch(found.account.epoch, now), looked", "epoch: { let _ = now; found.account.epoch }, looked"),
    ("a key that the owner removes ends nothing", PAGES, "    let ticket = begin_anew(turn, &found, &keys, &mut batch)?;\n    let text = if keys", "    yubikeys::put(&found, keys.clone(), found.account.epoch, &mut batch)?;\n    let text = if keys"),
    ("the ticket from before the first key goes on", PAGES, "found.account.still_has(ticket.epoch)", "ticket.epoch <= found.account.epoch"),
    ("a ticket lasts for ever", PAGES, "Ticket::read(&text, &turn.server.apps.touch_key, LIVES, turn.now)", "Ticket::read(&text, &turn.server.apps.touch_key, u64::MAX, turn.now)"),
    ("a ticket of the other list", OAUTH, 'secret("yubikeys")', 'secret("oauth list")'),
    ("an app password opens the page", PAGES, "    if app.is_some() {", "    if false && app.is_some() {"),
    ("a form from anywhere", OAUTH, "        from_our_page(server, route, head)?;\n", ""),
    ("the page in a frame", PAGES, "    stands_alone(turn.head)?;\n", ""),
    ("no page without OAuth", OAUTH, "(has_oauth || touches::is_here(path))", "has_oauth"),
    ("a page without the setting", PAGES, "    if turn.server.config.yubico.is_none() {\n        return Ok(Done::read(page::no_keys(turn.server)));\n    }\n    Ok(", "    Ok("),
    ("the field is only for those with a key", PAGE, "asks == Asks::Touch || server.config.yubico.is_some()", "asks == Asks::Touch"),
    ("a name that is a tag", PAGE, '.raw("<section><h2>").text(&key.name)', '.raw("<section><h2>").raw(Box::leak(key.name.clone().into_boxed_str()))'),
    ("a new key isn't checked by Yubico", YUBIKEYS, "        (Enrolment::Ask, Sent::Otp(otp)) => enrol(&known, sent, Some(ask(turn, &otp)?)),\n", "        (Enrolment::Ask, Sent::Otp(otp)) => Enrolment::New(Key { id: *otp.first_chunk().unwrap(), last: 0 }),\n"),
]

if __name__ == "__main__":
    sys.exit(mutants.main(MUTANTS, "yubikeys"))
