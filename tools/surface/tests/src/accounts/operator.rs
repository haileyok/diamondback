//! What the operator does with accounts. It takes no code and no password of the owner, so it also does what a thief with a session must not: each of these ends what
//! the owner's own way would end, and leaves the rest as it is.

use super::deletion::folder;
use super::directory::operations;
use super::held::{free_all, mark, read, tell};
use super::invites::{invite, invite_at, used};
use super::mails::{TOO_SOON, age, confirm, mailed, mails, request_reset, reset, rest, said, someone, update};
use super::sessions::{app_password, go, is_revoked, number_of, refresh, sign_in};
use super::signup::alice;
use super::status::{DOWN, UP, meanwhile, meanwhile_job, news, order};
use super::steps::{Act, Stop, change, fetched, put, ready, row, rows, settle_in, text, walk};
use crate::world::{Ask, Reply, World, dig, now_ms};
use json::Json;
use server::{Failure, Invite, Step};
use store::Reads;

const ALICE: &str = "alice@example.com";
const MALLORY: &str = "mallory@elsewhere.example";
const NOBODY: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const IN_USE: &str = "This email address is already in use, please use a different email.";
const UNSUPPORTED: &str = "This email address is not supported, please use a different email.";

fn say(method: &str, body: &str) -> Ask {
    Ask::post(&format!("com.atproto.admin.{method}"), body).admin()
}

pub fn delete(did: &str) -> Ask {
    say("deleteAccount", &format!(r#"{{"did":"{did}"}}"#))
}

fn shut(did: &str) -> Ask {
    say("disableAccountInvites", &format!(r#"{{"account":"{did}"}}"#))
}

fn open(did: &str) -> Ask {
    say("enableAccountInvites", &format!(r#"{{"account":"{did}","note":"x"}}"#))
}

fn set_email(name: &str, email: &str) -> Ask {
    say("updateAccountEmail", &format!(r#"{{"account":"{name}","email":"{email}"}}"#))
}

pub fn set_handle(did: &str, handle: &str) -> Ask {
    say("updateAccountHandle", &format!(r#"{{"did":"{did}","handle":"{handle}"}}"#))
}

fn set_password(did: &str, password: &str) -> Ask {
    say("updateAccountPassword", &format!(r#"{{"did":"{did}","password":"{password}"}}"#))
}

/// `more` as `,"subject":".."`.
fn write_to(did: &str, content: &str, more: &str) -> Ask {
    say("sendEmail", &format!(r#"{{"recipientDid":"{did}","senderDid":"did:web:mods.zz","content":"{content}"{more}}}"#))
}

#[track_caller]
fn done(reply: Reply) {
    assert_eq!((reply.status, reply.body.len()), (200, 0), "{}", reply.text());
}

/// The keys of owner 0.
fn keys(world: &World) -> Vec<String> {
    rows(world, 0, "").into_iter().map(|row| row.0).collect()
}

fn upload(token: &str, bytes: &str) -> Ask {
    Ask::upload("com.atproto.repo.uploadBlob", "text/plain", bytes.as_bytes()).bearer(token)
}

// ---- deleteAccount

#[test]
fn nothing_is_left_of_an_account_that_the_operator_deletes() {
    for state in ["on", "off", "down", "held"] {
        let world = World::new();
        let (made, did, token) = someone(&world, "alice");
        let (bob, _, bobs_token) = someone(&world, "bob");
        let (number, bobs) = (number_of(&world, &made), number_of(&world, &bob));
        app_password(&world, &did, "phone", "phone-pass", true);
        for token in [&token, &bobs_token] {
            world.ask(&upload(token, "one")).ok();
        }
        let note = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#);
        let write = Ask::post("com.atproto.repo.createRecord", &note).bearer(&token);
        world.ask(&write).ok();
        go(&world, &request_reset(ALICE)).ok();
        let code = mailed(&world, "password reset");
        go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
        match state {
            "off" => drop(world.ask(&Ask::post("com.atproto.server.deactivateAccount", "{}").bearer(&token)).ok()),
            "down" => drop(go(&world, &order(&did, DOWN)).ok()),
            "held" => drop(go(&world, &update(&token, MALLORY, "")).ok()),
            _ => {}
        }
        assert_eq!(rows(&world, 0, "y/").len(), (state == "held") as usize);
        let (of_bob, sent) = (rows(&world, bobs, ""), mails(&world));
        done(go(&world, &delete(&did)));

        assert!(world.server.store.view(number, Reads::Wait).is_none() && world.server.store.account(&did).is_none(), "{state}");
        assert!(!folder(&world, number).exists() && folder(&world, bobs).exists(), "{state}");
        let left = keys(&world);
        assert!(left[0].starts_with("b/") && left[0].contains(&format!("/{bobs}/")), "{state}: {left:?}");
        assert_eq!(left[1..], ["e/bob@example.com", "h/bob.pds.test"], "{state}");
        assert!(rows(&world, bobs, "") == of_bob && mails(&world) == sent, "{state}");
        // Whoever reads all events hears only that of her.
        let names_her = |value: Option<&cbor::Value>| matches!(value, Some(cbor::Value::Text(text)) if *text == did);
        let of_her = |event: &&(String, cbor::Value)| names_her(event.1.get("did")) || names_her(event.1.get("repo"));
        let of_her = || world.events().iter().filter(of_her).map(|event| event.0.clone()).collect::<Vec<_>>();
        assert_eq!(of_her(), ["#account"], "{state}");
        assert_eq!(news(&world, &did, world.events().len() - 1), ["#account deleted"], "{state}");

        // Nothing that she had opens anything.
        world.ask(&write).is(403, "AccountNotFound", "Account not found");
        go(&world, &refresh(&made.at("refreshJwt"))).is(400, "InvalidRequest", &format!("Could not find user info for account: {did}"));
        for password in ["alice-pass", "phone-pass"] {
            go(&world, &sign_in(&did, password)).is(401, "AuthenticationRequired", "Invalid identifier or password");
        }
        go(&world, &reset(&code, "another-pass")).is(400, "InvalidToken", "Token is invalid");

        // As in the reference, there may be somebody who missed it: so it can be said again, and changes nothing here.
        done(go(&world, &delete(&did)));
        assert_eq!((keys(&world), of_her().len()), (left, 2), "{state}");
        assert_eq!(news(&world, &did, world.events().len() - 1), ["#account deleted"], "{state}");
        // Somebody else may have the names.
        let (_, next, _) = someone(&world, "alice");
        assert_ne!(next, did);
        go(&world, &delete("alice.pds.test")).is(400, "InvalidRequest", "Invalid DID (got \"alice.pds.test\") at $.did");
        assert!(world.server.store.account(&next).is_some());
    }
}

#[test]
fn what_changes_right_before_the_operator_deletes_an_account() {
    // Whatever the first look at the account didn't see goes too.
    for what in ["a code", "an address", "an upload", "the same upload", "a session", "a deletion"] {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        if what == "the same upload" {
            world.ask(&upload(&token, "late")).ok();
            // In the same millisecond the next one would have nothing to write, as its time is all that it changes.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        match what {
            "a code" => meanwhile_job(&world, ready(&world, &request_reset(ALICE), 1), 0),
            "an address" => meanwhile(&world, &update(&token, MALLORY, "")),
            "a session" => meanwhile_job(&world, ready(&world, &sign_in(ALICE, "alice-pass"), 1), 0),
            "a deletion" => meanwhile(&world, &delete(&did)),
            _ => {
                let mut late = upload(&token, "late").job();
                assert!(matches!(late.run(&world.server, Reads::Cached), Step::Keep));
                assert!(late.keep(&world.server));
                let server = world.server.clone();
                world.server.store.standin_meanwhile(Box::new(move || {
                    assert!(matches!(late.run(&server, Reads::Cached), Step::Commit(..)));
                }));
            }
        }
        done(go(&world, &delete(&did)));
        if what == "the same upload" {
            // Nothing that the batch expects has changed. A note is left, of an account that isn't here, and goes when its time is over.
            assert!(keys(&world).len() == 1 && keys(&world)[0].starts_with("b/"));
            server::sweep_staged(&world.server, now_ms() + 7 * 3_600_000, &|_| ());
        }
        assert_eq!(keys(&world), Vec::<String>::new(), "{what}");
        assert!(world.server.store.account(&did).is_none() && std::fs::read_dir(&world.server.config.blobs).map_or(0, |all| all.count()) == 0, "{what}");
    }
    // And whoever comes a moment later finds nobody.
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    meanwhile(&world, &delete(&did));
    go(&world, &update(&token, MALLORY, "")).is(403, "AccountNotFound", "Account not found");
    assert_eq!(keys(&world), Vec::<String>::new());

    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let from = world.events().len();
    world.server.store.standin_full(true);
    go(&world, &delete(&did)).is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_full(false);
    assert!(world.server.store.account(&did).is_some() && world.events().len() == from);
    world.server.store.standin_conflicts(5);
    world.server.store.standin_cold(0);
    done(go(&world, &delete(&did)));
    assert_eq!(news(&world, &did, world.events().len() - 1), ["#account deleted"]);
}

// ---- Invite codes

#[test]
fn whether_an_account_gets_codes_for_others() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let (from, before) = (world.events().len(), read(&world, &did));
    for state in ["on", "off", "down"] {
        change(&world, &did, |account| match state {
            "off" => account.deactivated = Some(1),
            "down" => account.takedown = Some("x".into()),
            _ => {}
        });
        for is_shut in [true, false] {
            let ask = if is_shut { shut(&did) } else { open(&did) };
            // The second time there is nothing to write.
            for writes in [1, 0] {
                let submits = world.server.store.standin_submits();
                done(go(&world, &ask));
                assert_eq!((read(&world, &did).no_invites, world.server.store.standin_submits() - submits), (is_shut, writes), "{state}");
            }
        }
    }
    // Nothing else of it has changed, and nobody else hears of it.
    change(&world, &did, |account| (account.deactivated, account.takedown) = (None, None));
    assert!(row(&world, number, b"a/").unwrap() == before.write() && world.events().len() == from);
    go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&token)).ok();

    // As in the reference, whoever asks doesn't hear that there is nobody.
    let submits = world.server.store.standin_submits();
    done(go(&world, &shut(NOBODY)));
    assert_eq!(world.server.store.standin_submits(), submits);

    // What changes at the same time isn't lost.
    meanwhile(&world, &Ask::post("com.atproto.server.deactivateAccount", "{}").bearer(&token));
    done(go(&world, &shut(&did)));
    let account = read(&world, &did);
    assert!(account.no_invites && account.deactivated.is_some());
}

/// All codes, as `one:3` or `one:3:off`.
fn codes(world: &World) -> Vec<String> {
    let shown = |(key, row): (String, Vec<u8>)| {
        let invite = Invite::read(&row).unwrap();
        format!("{}:{}{}", &key[2..], invite.left, if invite.is_disabled { ":off" } else { "" })
    };
    rows(world, 0, "i/").into_iter().map(shown).collect()
}

fn turn_off(codes: &str, accounts: &str) -> Ask {
    say("disableInviteCodes", &format!(r#"{{"codes":[{codes}],"accounts":[{accounts}]}}"#))
}

#[test]
fn codes_that_are_turned_off() {
    let world = World::with(|config| config.invite_required = true);
    let (anna, bert) = ("did:web:anna.zz", "did:web:bert.zz");
    for (code, left, owner) in [("a", 3, "admin"), ("b", 0, "admin"), ("c", 1, "admin"), ("d", 2, anna), ("e", 1, anna), ("f", 1, bert)] {
        invite(&world, code, left, false, owner);
    }
    used(&world, "b", &[(anna, "2026-12-19T00:00:00.000Z")]);
    let others = |world: &World| rows(world, 0, "").into_iter().filter(|row| !row.0.starts_with("i/")).collect::<Vec<_>>();
    let before = others(&world);
    // Codes of the operator's own go only by their names.
    for accounts in [r#""admin""#.to_string(), format!(r#""{bert}","admin""#)] {
        go(&world, &turn_off(r#""a""#, &accounts)).is(400, "InvalidRequest", "cannot disable admin invite codes");
    }
    for ask in [turn_off("", ""), say("disableInviteCodes", "{}"), turn_off(&format!(r#""z","","{}""#, "x".repeat(2000)), &format!(r#""{NOBODY}","","did:web:ann""#))] {
        let submits = world.server.store.standin_submits();
        done(go(&world, &ask));
        assert_eq!(world.server.store.standin_submits(), submits);
    }
    assert_eq!(codes(&world), ["a:3", "b:0", "c:1", "d:2", "e:1", "f:1"]);
    for writes in [1, 0] {
        let submits = world.server.store.standin_submits();
        done(go(&world, &turn_off(r#""a","a","b","z""#, &format!(r#""{anna}""#))));
        assert_eq!(codes(&world), ["a:3:off", "b:0:off", "c:1", "d:2:off", "e:1:off", "f:1"]);
        assert_eq!(world.server.store.standin_submits() - submits, writes);
    }
    assert!(others(&world) == before && world.events().is_empty());
    let join = |code: &str| go(&world, &alice(&format!(r#""inviteCode":"{code}""#)));
    for code in ["a", "d"] {
        join(code).is(400, "InvalidInviteCode", "Provided invite code not available");
    }
    // Somebody comes with one at the same moment. Both count.
    let late = ready(&world, &alice(r#""inviteCode":"c""#), 3);
    meanwhile_job(&world, late, 0);
    done(go(&world, &turn_off(r#""a","c""#, "")));
    assert_eq!(codes(&world)[2], "c:0:off");
    // The same with an account's code, whose name nobody has given. One that the operator makes at that moment stays, as if it came a moment later.
    invite(&world, "g", 2, false, bert);
    let late = ready(&world, &alice(r#""inviteCode":"g","handle":"gina.pds.test","email":"gina@example.com""#), 3);
    meanwhile_job(&world, late, 0);
    done(go(&world, &turn_off("", &format!(r#""{bert}""#))));
    assert_eq!((&codes(&world)[5..], rows(&world, 0, "u/g").len()), (&["f:1:off".to_string(), "g:1:off".to_string()][..], 1));
    invite(&world, "f", 1, false, bert);
    meanwhile(&world, &Ask::post("com.atproto.server.createInviteCode", &format!(r#"{{"useCount":1,"forAccount":"{bert}"}}"#)).admin());
    done(go(&world, &turn_off("", &format!(r#""{bert}""#))));
    assert_eq!(codes(&world).iter().filter(|code| !code.ends_with(":off")).count(), 1);
    invite(&world, "f", 1, false, bert);
    // And whoever comes a moment later doesn't get in.
    let mut late = ready(&world, &alice(r#""inviteCode":"f","handle":"bert.pds.test","email":"bert@example.com""#), 1);
    done(go(&world, &turn_off(r#""f""#, "")));
    assert_eq!(super::steps::walk_job(&world, &mut late, |_, _| Act::Go).reply.status, 400);
    assert_eq!((codes(&world)[5].as_str(), rows(&world, 0, "u/f").len()), ("f:1:off", 0));
}

/// Old programs wrote no row that says which codes are an account's, and one that comes back for a while still writes none. Whoever turns an account's codes
/// off would hear a 200, and those would go on.
#[test]
fn codes_that_an_older_program_made() {
    let world = World::with(|config| config.invite_required = true);
    let (anna, bert) = ("did:web:anna.zz", "did:web:bert.zz");
    // More than one page of them, whose names are in no order of their owners
    let owner_of = |number: usize| [anna, bert, "admin"][number % 3];
    for number in 0..1300 {
        invite(&world, &format!("{number:04}"), 1, false, owner_of(number));
    }
    let listed: Vec<_> = rows(&world, 0, "v/").into_iter().filter(|row| !row.0.ends_with('1')).collect();
    assert!(listed.len() > 700);
    put(&world, 0, listed.into_iter().map(|row| (row.0.into_bytes(), None)).collect());

    done(go(&world, &turn_off("", &format!(r#""{anna}""#))));
    let after = codes(&world);
    assert_eq!(after.len(), 1300);
    for (number, code) in after.iter().enumerate() {
        assert_eq!(code.ends_with(":off"), owner_of(number) == anna, "{code}");
    }
    go(&world, &alice(r#""inviteCode":"0000""#)).is(400, "InvalidInviteCode", "Provided invite code not available");
    go(&world, &alice(r#""inviteCode":"0001""#)).ok();
}

#[test]
fn five_thousand_codes_at_once() {
    let world = World::new();
    let owner = "did:web:anna.zz";
    for number in 0..5000 {
        invite_at(&world, &format!("{number}"), 1, false, owner, number);
    }
    invite(&world, "one", 1, false, "admin");
    let message = "Too many invite codes. Maximum is 5000 at once.";
    go(&world, &turn_off(r#""one""#, &format!(r#""{owner}""#))).is(400, "InvalidRequest", message);
    assert!(codes(&world).iter().all(|code| !code.ends_with(":off")));
    // Each by its name. A body of any other method of the operator's may not have so many values.
    let named: Vec<String> = (0..5000).map(|number| format!(r#""{number}""#)).collect();
    done(go(&world, &turn_off(&named.join(","), "")));
    // As it was, and now those of the account
    for number in 0..5000 {
        invite_at(&world, &format!("{number}"), 1, false, owner, number);
    }
    done(go(&world, &turn_off("", &format!(r#""{owner}""#))));
    // What is off already doesn't count.
    done(go(&world, &turn_off(r#""one""#, &format!(r#""{owner}""#))));
    assert!(codes(&world).len() == 5001 && codes(&world).iter().all(|code| code.ends_with(":off")));
}

// ---- sendEmail

#[track_caller]
fn last_mail(world: &World) -> Json {
    world.net.lock().unwrap().mails.last().expect("no mail").clone()
}

#[test]
fn a_mail_from_the_moderators() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let from = world.events().len();
    for (more, subject) in [
        ("", "Message via your PDS"),
        (r#","subject":"""#, "Message via your PDS"),
        (r#","subject":" \r\n ""#, "Message via your PDS"),
        (r#","subject":" About your post ","comment":"nobody reads this""#, "About your post"),
        // Whatever ends a line would begin another header.
        (r#","subject":"Hi\r\nBcc: x@evil.zz\u000b\u0000\u0085\u007f!""#, "Hi  Bcc: x@evil.zz    !"),
        (r#","subject":"Gr\u00fc\u00dfe \ud83d\ude00""#, "Gr\u{fc}\u{df}e \u{1f600}"),
    ] {
        rest(&world);
        let sent = go(&world, &write_to(&did, r#"<p>Hello <b>you</b>,</p><p>your &amp; <a href=\"https://a.zz\">post</a>\r\nBcc: x</p>"#, more)).ok();
        assert_eq!(sent.text(), r#"{"sent":true}"#);
        let mail = last_mail(&world);
        let Json::Object(members) = &mail else { panic!() };
        assert_eq!(members.iter().map(|member| member.0.as_str()).collect::<Vec<_>>(), ["from", "to", "subject", "text"]);
        assert_eq!((text(&mail, "from"), text(&mail, "to"), text(&mail, "subject")), ("pds@pds.test".into(), ALICE.into(), subject.into()));
        assert_eq!(text(&mail, "text"), "Hello you,\n\nyour & post (https://a.zz) Bcc: x");
    }
    assert_eq!(mails(&world), 6);

    // Whatever state it is in
    for state in ["off", "down"] {
        rest(&world);
        change(&world, &did, |account| if state == "off" { account.deactivated = Some(1) } else { account.takedown = Some("x".into()) });
        go(&world, &write_to(&did, "a", "")).ok();
    }
    change(&world, &did, |account| account.takedown = None);
    assert_eq!((mails(&world), world.events().len()), (8, from));

    // Two minutes between two, but the owner's own mails go on.
    go(&world, &write_to(&did, "b", "")).is(429, "RateLimitExceeded", TOO_SOON);
    go(&world, &request_reset(ALICE)).ok();
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
    assert_eq!(mails(&world), 10);
    rest(&world);

    // How long
    let subject = |length: usize| format!(r#","subject":"{}""#, "x".repeat(length));
    go(&world, &write_to(&did, "a", &subject(251))).is(400, "InvalidRequest", "The subject is too long. Maximum is 250 characters");
    go(&world, &write_to(&did, "a", &subject(250))).ok();
    rest(&world);
    let long = "The mail is too long. Maximum is 60000 bytes";
    go(&world, &write_to(&did, &"x".repeat(60_000), "")).is(400, "InvalidRequest", long);
    // As JSON, which writes some characters with six bytes
    go(&world, &write_to(&did, &"\\\"".repeat(30_000), "")).is(400, "InvalidRequest", long);
    go(&world, &write_to(&did, &"x".repeat(59_000), "")).ok();
    assert_eq!(mails(&world), 12);

    rest(&world);
    go(&world, &write_to(NOBODY, "a", "")).is(400, "InvalidRequest", "Recipient not found");
    change(&world, &did, |account| account.email = None);
    go(&world, &write_to(&did, "a", "")).is(400, "InvalidRequest", "account does not have an email address");
    assert_eq!(mails(&world), 12);
}

#[test]
fn a_mail_from_the_moderators_that_does_not_go_out() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let ask = write_to(&did, "a", "");
    // It didn't go out, so whoever asks again needn't wait.
    for failure in [Failure::NoRoom, Failure::Unsent] {
        let reply = walk(&world, &ask, |_, _| Act::Answer(Err(failure.clone()))).reply;
        assert!(reply.status >= 500, "{}", reply.text());
    }
    // Who knows whether this one did
    walk(&world, &ask, |_, _| Act::Answer(fetched(502, ""))).reply.is(500, "InternalServerError", "Internal Server Error");
    go(&world, &ask).is(429, "RateLimitExceeded", TOO_SOON);
    rest(&world);
    // One mail for one request, wherever the account's address goes in the meantime.
    let mut number = 0;
    let walked = walk(&world, &ask, |_, _| {
        number += 1;
        go(&world, &update(&token, &format!("mallory{number}@elsewhere.example"), "")).ok();
        Act::Go
    });
    assert_eq!((walked.reply.ok().text(), walked.stops.len(), text(&last_mail(&world), "to")), (r#"{"sent":true}"#.into(), 1, ALICE.into()));

    // A server without mail sends nothing, and says so.
    let world = World::with(|config| config.mail_from = None);
    let (_, did, _) = someone(&world, "alice");
    let walked = walk(&world, &write_to(&did, "a", ""), |_, _| panic!("something is sent"));
    assert_eq!(walked.reply.ok().text(), r#"{"sent":false}"#);
}

#[test]
fn five_mails_from_the_moderators_in_an_hour() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (_, did, _) = someone(&world, "alice");
    let (_, bobs, _) = someone(&world, "bob");
    for count in 0..7 {
        rest(&world);
        let reply = go(&world, &write_to(&did, "a", ""));
        assert_eq!(reply.status, if count < 5 { 200 } else { 429 }, "{count}: {}", reply.text());
        // A new password isn't a reason for more.
        done(go(&world, &set_password(&did, "alice-pass")));
    }
    assert_eq!(mails(&world), 5);
    go(&world, &write_to(&bobs, "a", "")).ok();
    // The owner has as many as before.
    let token = go(&world, &sign_in(ALICE, "alice-pass")).ok().at("accessJwt");
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
}

// ---- updateAccountEmail

#[test]
fn another_address_from_the_operator() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let (_, _, bobs_token) = someone(&world, "bob");
    let number = number_of(&world, &made);
    go(&world, &Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&token)).ok();
    go(&world, &confirm(&token, ALICE, &mailed(&world, "email confirmation"))).ok();
    go(&world, &update(&token, ALICE, r#","emailAuthFactor":true"#)).ok();
    go(&world, &request_reset(ALICE)).ok();
    let code = mailed(&world, "password reset");
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
    assert_eq!((said(&world, &token), rows(&world, number, "m/").len()), ((ALICE.into(), true, true), 2));
    let (from, sent, events) = (read(&world, &did), mails(&world), world.events().len());

    // Neither a code nor the owner is asked. Nobody has shown that it is the owner's, and no code from before is good for it. Whoever has a session keeps it.
    done(go(&world, &set_email(&did, "Alice@Elsewhere.Example")));
    assert_eq!(said(&world, &token), ("alice@elsewhere.example".into(), false, false));
    let expected = server::Account { email: Some("alice@elsewhere.example".into()), confirmed: None, wants_code: false, ..from.clone() };
    assert!(row(&world, number, b"a/").unwrap() == expected.write());
    let names = ["e/alice@elsewhere.example", "e/bob@example.com", "h/alice.pds.test", "h/bob.pds.test"];
    assert_eq!((keys(&world), rows(&world, number, "m/").len()), (names.map(String::from).to_vec(), 0));
    assert_eq!((mails(&world), world.events().len()), (sent, events));
    go(&world, &reset(&code, "another-pass")).is(400, "InvalidToken", "Token is invalid");
    go(&world, &sign_in("alice@elsewhere.example", "alice-pass")).ok();
    go(&world, &sign_in(ALICE, "alice-pass")).is(401, "AuthenticationRequired", "Invalid identifier or password");
    // The one from before is free at once.
    go(&world, &update(&bobs_token, ALICE, "")).ok();
    go(&world, &set_email(&did, ALICE)).is(400, "InvalidRequest", IN_USE);

    // By name too, and in every state. The same address again begins anew too.
    for (state, name) in [("on", "alice.pds.test"), ("off", did.as_str()), ("down", did.as_str())] {
        change(&world, &did, |account| {
            account.confirmed = Some(1);
            match state {
                "off" => account.deactivated = Some(1),
                "down" => account.takedown = Some("x".into()),
                _ => {}
            }
        });
        put(&world, number, vec![(b"m/delete".to_vec(), Some(b"x".to_vec()))]);
        let email = if state == "off" { "alice3@example.com" } else { "alice@elsewhere.example" };
        done(go(&world, &set_email(name, email)));
        let account = read(&world, &did);
        assert_eq!((account.email.as_deref(), account.confirmed, rows(&world, number, "m/").len()), (Some(email), None, 0), "{state}");
        assert_eq!(keys(&world).iter().filter(|key| key.starts_with("e/")).count(), 3, "{state}: bob has the one from before too, for 72 hours");
    }

    let before = rows(&world, number, "");
    for email in ["", "alice", "a@b", "a b@example.com", "a@example.com\\r\\nBcc: x@evil.zz", "a@b@example.com"] {
        go(&world, &set_email(&did, email)).is(400, "InvalidRequest", UNSUPPORTED);
    }
    go(&world, &set_email(NOBODY, "a@example.com")).is(400, "InvalidRequest", &format!("Account does not exist: {NOBODY}"));
    go(&world, &set_email("carl.pds.test", "a@example.com")).is(400, "InvalidRequest", "Account does not exist: carl.pds.test");
    assert!(rows(&world, number, "") == before);
    // One that throws its mails away, which nobody may sign up with
    go(&world, &alice(r#""handle":"carl.pds.test","email":"a@mailinator.com""#)).is(400, "InvalidRequest", UNSUPPORTED);
    done(go(&world, &set_email(&did, "a@mailinator.com")));
}

/// Somebody has changed the address without a code. What the operator says ends that: whoever has a session can begin it again, so a new password comes first.
#[test]
fn an_address_from_the_operator_for_an_account_that_is_held() {
    for is_told in [false, true] {
        for email in [ALICE, MALLORY, "alice2@example.com"] {
            let world = World::new();
            let (_, did, token) = someone(&world, "alice");
            go(&world, &update(&token, MALLORY, "")).ok();
            if is_told {
                tell(&world, &did);
            }
            assert_eq!(keys(&world), ["e/alice@example.com", "e/mallory@elsewhere.example", "h/alice.pds.test", "y/00000001"]);
            done(go(&world, &set_email(&did, email)));
            assert!(mark(&world, &did).is_none());
            assert_eq!((keys(&world), read(&world, &did).email), (vec![format!("e/{email}"), "h/alice.pds.test".into()], Some(email.into())));
            // A code for the identity goes out again.
            rest(&world);
            go(&world, &Ask::poke("com.atproto.identity.requestPlcOperationSignature").bearer(&token)).ok();
            assert_eq!(text(&last_mail(&world), "to"), email);
        }
    }
    // One that is held for somebody else isn't free.
    let world = World::new();
    let (_, _, token) = someone(&world, "alice");
    let (_, bobs, _) = someone(&world, "bob");
    go(&world, &update(&token, MALLORY, "")).ok();
    for email in [ALICE, MALLORY] {
        go(&world, &set_email(&bobs, email)).is(400, "InvalidRequest", IN_USE);
    }
}

#[test]
fn what_changes_while_the_operator_sets_an_address() {
    for what in ["another address", "a code", "a password", "a takedown"] {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        match what {
            "another address" => meanwhile(&world, &update(&token, MALLORY, "")),
            "a code" => meanwhile_job(&world, ready(&world, &request_reset(ALICE), 1), 0),
            "a password" => meanwhile_job(&world, ready(&world, &set_password(&did, "new-pass"), 1), 0),
            _ => meanwhile(&world, &order(&did, DOWN)),
        }
        done(go(&world, &set_email(&did, "alice2@example.com")));
        let (account, number) = (read(&world, &did), world.server.store.account(&did).unwrap());
        assert_eq!((account.email.as_deref(), account.readdressed.is_none()), (Some("alice2@example.com"), true), "{what}");
        assert_eq!((keys(&world), rows(&world, number, "m/").len()), (vec!["e/alice2@example.com".into(), "h/alice.pds.test".into()], 0), "{what}");
        assert_eq!((account.epoch > 0, account.takedown.is_some()), (what.starts_with("a ") && what != "a code", what == "a takedown"), "{what}");
    }
    // Any other code leaves the account as it is, so it isn't noticed. It is good for nothing at another address, and also if the account comes back to the one that it went to.
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let request = Ask::poke("com.atproto.server.requestEmailUpdate").bearer(&token);
    let codes = || rows(&world, number, "m/").into_iter().map(|row| row.0).collect::<Vec<_>>();
    let use_it = |code: &str| go(&world, &update(&token, MALLORY, &format!(r#","token":"{code}""#)));
    change(&world, &did, |account| account.confirmed = Some(1));
    meanwhile_job(&world, ready(&world, &request, 1), 0);
    done(go(&world, &set_email(&did, "alice2@example.com")));
    let code = mailed(&world, "email update");
    assert_eq!(codes(), ["m/update"]);
    use_it(&code).is(400, "InvalidToken", "Token is invalid");
    done(go(&world, &set_email(&did, ALICE)));
    assert!(codes().is_empty());
    use_it(&code).is(400, "InvalidToken", "Token is invalid");
    // If it stays the same one, the code counts. Whoever has a session and reads that mailbox could get as far a moment later, with a code that confirms the address first.
    rest(&world);
    change(&world, &did, |account| account.confirmed = Some(1));
    meanwhile_job(&world, ready(&world, &request, 1), 0);
    done(go(&world, &set_email(&did, ALICE)));
    assert_eq!((codes(), read(&world, &did).confirmed), (vec!["m/update".to_string()], None));
    done(use_it(&mailed(&world, "email update")));

    // Somebody had it before, and the time in which it is held for them is over. They want it back right now, and come too late.
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let (_, bobs, _) = someone(&world, "bob");
    done(go(&world, &update(&token, MALLORY, "")));
    free_all(&world);
    let (mut back, server) = (update(&token, ALICE, "").job(), world.server.clone());
    world.server.store.standin_meanwhile(Box::new(move || {
        let Step::Answer(response) = back.run(&server, Reads::Wait) else { panic!("it is written") };
        assert_eq!(response.status, 400);
    }));
    done(go(&world, &set_email(&bobs, ALICE)));
    assert_eq!((read(&world, &did).email.as_deref(), read(&world, &bobs).email.as_deref()), (Some(MALLORY), Some(ALICE)));

    // Somebody signs up with it at the same time.
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let carol = alice(r#""handle":"carol.pds.test","email":"carol@example.com""#);
    walk(&world, &carol, |_, _| {
        go(&world, &set_email(&did, "Carol@example.com")).is(400, "InvalidRequest", IN_USE);
        Act::Go
    })
    .reply
    .ok();
    assert_eq!((read(&world, &did).email.as_deref(), world.server.holds.count()), (Some(ALICE), 0));
}

// ---- updateAccountHandle

#[test]
fn a_handle_from_the_operator() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let (_, _, _) = someone(&world, "bob");
    // No owner may have these: a name of the server's own, and one that is an insult. The operator is who decides that.
    let insult = "kike.pds.test";
    for handle in ["admin.pds.test", insult, "Alice.PDS.test"] {
        let from = world.events().len();
        let old = read(&world, &did).handle;
        if handle != "Alice.PDS.test" {
            let refused = go(&world, &Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"{handle}"}}"#)).bearer(&token));
            assert_eq!(refused.status, 400, "{handle}");
        }
        let walked = walk(&world, &set_handle(&did, handle), |_, _| Act::Go);
        assert_eq!(walked.names(), ["GET plc.test", "POST plc.test"]);
        done(walked.reply);
        let handle = handle.to_lowercase();
        assert_eq!((read(&world, &did).handle, news(&world, &did, from)), (handle.clone(), vec![format!("#identity {handle}")]));
        assert_eq!(text(operations(&world, &did).last().unwrap(), "alsoKnownAs/0"), format!("at://{handle}"));
        let mut names = vec![format!("h/{handle}"), "h/bob.pds.test".to_string()];
        names.sort();
        assert_eq!(rows(&world, 0, "h/").into_iter().map(|row| row.0).collect::<Vec<_>>(), names, "{old}");
    }
    // Nothing ends by that.
    go(&world, &refresh(&made.at("refreshJwt"))).ok();

    // What isn't a name, or is somebody's
    let before = (keys(&world), operations(&world, &did).len(), world.events().len());
    for (handle, name, message) in [
        ("bob.pds.test", "HandleNotAvailable", "Handle already taken: bob.pds.test"),
        ("a.b.pds.test", "InvalidHandle", "Invalid characters in handle"),
        ("ab.pds.test", "InvalidHandle", "Handle too short"),
        ("abcdefghijklmnopqrs.pds.test", "InvalidHandle", "Handle too long"),
        ("alice.local", "InvalidHandle", "Handle TLD is invalid or disallowed"),
        ("alice.example.zz", "InvalidRequest", "External handle did not resolve to DID"),
    ] {
        go(&world, &set_handle(&did, handle)).is(400, name, message);
    }
    for (who, state) in [(NOBODY, "nobody"), (did.as_str(), "down")] {
        if state == "down" {
            change(&world, &did, |account| account.takedown = Some("x".into()));
        }
        let walked = walk(&world, &set_handle(who, "carol.pds.test"), |_, _| panic!("somebody is asked"));
        walked.reply.is(400, "InvalidRequest", "Account not found");
    }
    assert_eq!((keys(&world), operations(&world, &did).len(), world.events().len()), before);
    // One of the owner's own, for an account that is off
    change(&world, &did, |account| (account.takedown, account.deactivated) = (None, Some(1)));
    let url = "http://egress/dns/txt?name=_atproto.alice.own.zz".to_string();
    world.net.lock().unwrap().pages.insert(url, Ok((200, format!(r#"{{"records":["did={did}"]}}"#))));
    done(go(&world, &set_handle(&did, "alice.own.zz")));
    assert_eq!(read(&world, &did).handle, "alice.own.zz");
}

#[test]
fn the_operator_and_the_owner_want_another_handle() {
    let own = |token: &str| Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"carol.pds.test"}"#).bearer(token);
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let (_, bobs, bobs_token) = someone(&world, "bob");
    let walked = walk(&world, &set_handle(&did, "carol.pds.test"), |_, _| {
        go(&world, &own(&token)).is(400, "InvalidRequest", "Another request is changing the identity of this account");
        go(&world, &own(&bobs_token)).is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
        go(&world, &set_handle(&bobs, "carol.pds.test")).is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
        Act::Go
    });
    done(walked.reply);
    assert_eq!((operations(&world, &did).len(), operations(&world, &bobs).len(), world.server.holds.count()), (2, 1, 0));

    // Taken down while the directory is asked
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let walked = walk(&world, &set_handle(&did, "carol.pds.test"), |_, stop| {
        if !stop.is_post() {
            go(&world, &order(&did, DOWN)).ok();
        }
        Act::Go
    });
    walked.reply.is(400, "InvalidRequest", "Account not found");
    assert_eq!((operations(&world, &did).len(), read(&world, &did).handle.as_str()), (1, "alice.pds.test"));
    // Taken down once it has the operation: the directory has a handle that we know nothing of, and everybody has to see that. The operator puts it right.
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let is_correct = || go(&world, &Ask::get("com.atproto.repo.describeRepo", &format!("repo={did}"))).ok().at("handleIsCorrect");
    assert_eq!(is_correct(), "true");
    let walked = walk(&world, &set_handle(&did, "carol.pds.test"), |_, stop| {
        if stop.is_post() {
            go(&world, &order(&did, DOWN)).ok();
        }
        Act::Go
    });
    walked.reply.is(400, "InvalidRequest", "Account not found");
    go(&world, &order(&did, UP)).ok();
    assert_eq!((operations(&world, &did).len(), read(&world, &did).handle.as_str(), is_correct().as_str()), (2, "alice.pds.test", "false"));
    done(go(&world, &set_handle(&did, "alice.pds.test")));
    assert_eq!((operations(&world, &did).len(), is_correct().as_str()), (3, "true"));
    // The directory can't be reached.
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let walked = walk(&world, &set_handle(&did, "carol.pds.test"), |_, _| Act::Answer(Err(Failure::Other)));
    assert!(walked.reply.status >= 500 && read(&world, &did).handle == "alice.pds.test", "{}", walked.reply.text());
}

/// The PLC directory has nothing to do with a DID like that: its document is on its owner's server, who has to put another handle there first. And nobody but them can
/// end it.
#[test]
fn an_account_with_a_did_of_its_owners() {
    let world = World::new();
    let did = "did:web:alice.zz";
    settle_in(&world, did);
    let number = world.server.store.account(did).unwrap();
    let handle = read(&world, did).handle;
    put(&world, 0, vec![(format!("h/{handle}").into_bytes(), Some([&number.to_be_bytes()[..], did.as_bytes()].concat()))]);
    let url = "https://alice.zz/.well-known/did.json".to_string();
    let page = |status: u16, handle: &str| Ok((status, format!(r#"{{"id":"{did}","alsoKnownAs":["at://{handle}"]}}"#)));
    let answers = |answer: Result<(u16, String), Failure>| world.net.lock().unwrap().pages.insert(url.clone(), answer);

    let ask = set_handle(did, "carol.pds.test");
    answers(page(200, "other.pds.test"));
    go(&world, &ask).is(400, "InvalidRequest", "DID is not properly configured for handle");
    for answer in [page(500, "carol.pds.test"), Err(Failure::Other), Err(Failure::Unreachable)] {
        answers(answer);
        let refused = go(&world, &ask);
        assert!(refused.status >= 400 && read(&world, did).handle == handle && world.server.holds.count() == 0, "{}", refused.text());
    }
    answers(page(200, "carol.pds.test"));
    let from = world.events().len();
    let walked = walk(&world, &ask, |_, _| Act::Go);
    assert_eq!(walked.names(), ["GET alice.zz"]);
    done(walked.reply);
    assert_eq!((read(&world, did).handle.as_str(), news(&world, did, from)), ("carol.pds.test", vec!["#identity carol.pds.test".to_string()]));

    // Nobody else is asked about the rest.
    let nobody = |ask: Ask| walk(&world, &ask, |_, stop| if matches!(stop, Stop::Fetch(_)) { panic!("somebody is asked") } else { Act::Go }).reply;
    done(nobody(set_email(did, ALICE)));
    done(nobody(set_password(did, "from-the-operator")));
    let seen = nobody(Ask::get("com.atproto.admin.getAccountInfo", &format!("did={did}")).admin()).ok();
    assert_eq!((seen.at("handle"), seen.at("email")), ("carol.pds.test".to_string(), ALICE.to_string()));
    go(&world, &sign_in(did, "from-the-operator")).ok();
    done(nobody(delete(did)));
    assert!(world.server.store.account(did).is_none() && operations(&world, did).is_empty());
    assert_eq!((rows(&world, 0, "h/").len(), rows(&world, 0, "e/").len(), rows(&world, 0, "g/").len()), (0, 0, 0));
}

// ---- updateAccountPassword

#[test]
fn a_password_from_the_operator() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let (_, _, bobs_token) = someone(&world, "bob");
    let number = number_of(&world, &made);
    app_password(&world, &did, "phone", "phone-pass", true);
    let phone = go(&world, &sign_in(&did, "phone-pass")).ok();
    go(&world, &request_reset(ALICE)).ok();
    let code = mailed(&world, "password reset");
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
    go(&world, &update(&token, MALLORY, "")).ok();
    change(&world, &did, |account| (account.deactivated, account.wants_code) = (Some(1), true));
    let (from, sent, events) = (read(&world, &did), mails(&world), world.events().len());
    let names = keys(&world);
    let is_reset = |name: &String| name.starts_with("r/");
    assert_eq!(names.iter().filter(|name| is_reset(name)).count(), 0, "the thief's address has ended the code already");
    go(&world, &reset(&code, "another-pass")).is(400, "InvalidToken", "Token is invalid");

    done(go(&world, &set_password(&did, "from-the-operator")));
    // All that a password has opened is shut.
    for session in [&made, &phone] {
        is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
        is_revoked(&go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))));
    }
    assert!(rows(&world, number, "w/").is_empty());
    for password in ["alice-pass", "phone-pass"] {
        go(&world, &sign_in(&did, password)).is(401, "AuthenticationRequired", "Invalid identifier or password");
    }
    // But it says nothing about the address, so the account stays held, and the address before still hears of it.
    let epoch = read(&world, &did).epoch;
    assert!(epoch > from.epoch);
    let expected = server::Account { epoch, ..from };
    assert!(row(&world, number, b"a/").unwrap() == expected.write());
    assert_eq!((keys(&world), mails(&world), world.events().len()), (names, sent, events));
    go(&world, &sign_in(&did, "from-the-operator")).is(401, "AuthFactorTokenRequired", "A sign in code has been sent to your email address");
    change(&world, &did, |account| account.wants_code = false);
    let session = go(&world, &sign_in(&did, "from-the-operator")).ok();
    go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).ok();
    go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&bobs_token)).ok();

    // It counts in every state, and once more ends the sessions once more.
    go(&world, &order(&did, DOWN)).ok();
    done(go(&world, &set_password(&did, "from-the-operator")));
    go(&world, &order(&did, UP)).ok();
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    go(&world, &sign_in(&did, "from-the-operator")).ok();

    let before = rows(&world, number, "");
    for password in ["".to_string(), "x".repeat(257)] {
        let walked = walk(&world, &set_password(&did, &password), |_, _| panic!("it is hashed"));
        walked.reply.is(400, "InvalidRequest", "Invalid password length.");
    }
    // Whoever mistypes a DID has to hear of it.
    walk(&world, &set_password(NOBODY, "a-password"), |_, _| panic!("it is hashed")).reply.is(400, "InvalidRequest", "Account not found");
    walk(&world, &set_password(&did, "a-password"), |_, _| Act::Refuse).reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert!(rows(&world, number, "") == before);
    done(go(&world, &set_password(&did, &"x".repeat(256))));
}

#[test]
fn what_changes_while_the_operator_sets_a_password() {
    // Whatever somebody with a session makes in that moment goes too.
    for what in ["an app password", "a session", "a code", "an address"] {
        let world = World::new();
        let (made, did, token) = someone(&world, "alice");
        let number = number_of(&world, &made);
        let other = match what {
            "an app password" => Ask::post("com.atproto.server.createAppPassword", r#"{"name":"thief"}"#).bearer(&token).job(),
            "a session" => ready(&world, &sign_in(ALICE, "alice-pass"), 1),
            "a code" => ready(&world, &request_reset(ALICE), 1),
            _ => update(&token, MALLORY, "").job(),
        };
        let mut hashes = 0;
        let mut other = Some(other);
        let walked = walk(&world, &set_password(&did, "from-the-operator"), |_, _| {
            hashes += 1;
            meanwhile_job(&world, other.take().unwrap(), 0);
            Act::Go
        });
        done(walked.reply);
        // One hash is enough, however often the batch has to look again.
        assert_eq!(hashes, 1, "{what}");
        let left = (rows(&world, number, "w/").len(), rows(&world, number, "m/").len(), rows(&world, 0, "r/").len());
        assert_eq!((left, read(&world, &did).epoch > 0), ((0, 0, 0), true), "{what}");
        for (_, value) in rows(&world, number, "s/") {
            let Ok(session) = cbor::decode(&value, &cbor::Limits::RECORD) else { panic!() };
            assert!(!matches!(session.get("epoch"), Some(cbor::Value::Int(1))), "{what}");
        }
        assert_eq!(mark(&world, &did).is_some(), what == "an address");
        is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
        go(&world, &sign_in(&did, "from-the-operator")).ok();
    }
}

/// A code for a new password is on its way, in a mail that has gone out and whose code isn't written down yet, when somebody sets one. Codes from before that are worth nothing, so this one
/// never counts either. Whoever asked gets another.
#[test]
fn a_code_that_is_on_its_way_while_somebody_sets_a_password() {
    for by in ["the operator", "the owner"] {
        for is_late in [false, true] {
            let world = World::new();
            let (made, did, _) = someone(&world, "alice");
            let number = number_of(&world, &made);
            let ask = match by {
                "the operator" => set_password(&did, "new-pass"),
                _ => {
                    done(go(&world, &request_reset(ALICE)));
                    let first = rows(&world, number, "m/reset/")[0].0.clone();
                    age(&world, number, &first, 180_000);
                    reset(&mailed(&world, "password reset"), "new-pass")
                }
            };
            let mut late = ready(&world, &request_reset(ALICE), 1);
            let (code, sent) = (mailed(&world, "password reset"), mails(&world));
            if is_late {
                meanwhile_job(&world, ready(&world, &ask, 1), 0);
            } else {
                done(go(&world, &ask));
            }
            done(super::steps::walk_job(&world, &mut late, |_, _| Act::Go).reply);
            go(&world, &reset(&code, "mallory-pass")).is(400, "InvalidToken", "Token is invalid");
            let next = mailed(&world, "password reset");
            assert!(next != code && mails(&world) == sent + 1, "{by} {is_late}");
            go(&world, &sign_in(&did, "new-pass")).ok();
            done(go(&world, &reset(&next, "owners-pass")));
            go(&world, &sign_in(&did, "owners-pass")).ok();
        }
    }
    // The account is deleted, and somebody else gets the address.
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    let (_, bobs, _) = someone(&world, "bob");
    let mut late = ready(&world, &request_reset(ALICE), 1);
    done(go(&world, &delete(&did)));
    done(go(&world, &set_email(&bobs, ALICE)));
    super::steps::walk_job(&world, &mut late, |_, _| Act::Go).reply.is(429, "RateLimitExceeded", TOO_SOON);
    go(&world, &reset(&mailed(&world, "password reset"), "mallory-pass")).is(400, "InvalidToken", "Token is invalid");
    assert_eq!((mails(&world), keys(&world)), (1, vec!["e/alice@example.com".into(), "h/bob.pds.test".into()]));
}
