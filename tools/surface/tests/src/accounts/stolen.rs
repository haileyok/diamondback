//! What a stolen session does to the way out of it. A new password ends all sessions, and the code for it goes to the owner's address. Whoever only
//! has a session must not get in between, but by changing the address, which warnings.rs is about.

use super::directory::sign;
use super::held::{free_all, mark, read};
use super::mails::{age, confirm, mailed, mails, request_reset, reset, rest, said, someone, token, update};
use super::sessions::{app_password, go, is_revoked, number_of, refresh, sign_in};
use super::status::meanwhile;
use super::steps::{Act, Stop, alone, change, put, quick_hash, ready, rows, text, walk};
use crate::world::{Ask, Reply, World, now_ms};
use server::{Server, Step};
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use store::Reads;

const REQUEST_CONFIRMATION: &str = "com.atproto.server.requestEmailConfirmation";
const REQUEST_UPDATE: &str = "com.atproto.server.requestEmailUpdate";
const REQUEST_SIGNATURE: &str = "com.atproto.identity.requestPlcOperationSignature";
const REQUEST_DELETION: &str = "com.atproto.server.requestAccountDelete";
const CREATE_APP_PASSWORD: &str = "com.atproto.server.createAppPassword";
const DEACTIVATE: &str = "com.atproto.server.deactivateAccount";
const ACTIVATE: &str = "com.atproto.server.activateAccount";
const MINUTE: u64 = 60 * 1000;
const ALICE: &str = "alice@example.com";
const WRONG: &str = "AAAAA-AAAAA";

fn from(ip: &str, mut ask: Ask) -> Ask {
    ask.ip = ip.into();
    ask
}

/// The address that the account already has, with the thief at each place where they can come in between.
#[test]
fn the_same_address_ends_no_code() {
    // Where they are: before the owner asks, while the mail goes out, before the owner types the code in, while the password is hashed, and right
    // before the batch.
    for place in 0..5 {
        for is_confirmed in [false, true] {
            let world = World::new();
            let (_, did, stolen) = someone(&world, "alice");
            if is_confirmed {
                change(&world, &did, |account| account.confirmed = Some(1));
            }
            let times = Cell::new(0);
            let comes = |at: usize| {
                for email in [ALICE, "ALICE@example.COM"] {
                    if at == place {
                        times.set(times.get() + 1);
                        let before = (rows(&world, 0, ""), world.server.store.standin_submits(), mails(&world));
                        let reply = go(&world, &update(&stolen, email, ""));
                        if is_confirmed {
                            reply.is(400, "TokenRequired", "confirmation token required");
                        } else {
                            assert_eq!((reply.status, reply.body.len()), (200, 0));
                        }
                        assert!((rows(&world, 0, ""), world.server.store.standin_submits(), mails(&world)) == before);
                    }
                }
            };
            comes(0);
            let asked = walk(&world, &request_reset(ALICE), |_, stop| {
                assert!(stop.is_post());
                comes(1);
                Act::Go
            });
            asked.reply.ok();
            let code = mailed(&world, "password reset");
            comes(2);
            if place == 4 {
                times.set(2);
                meanwhile_nothing(&world, &update(&stolen, ALICE, ""));
            }
            let done = walk(&world, &reset(&code, "owners-pass"), |_, _| {
                comes(3);
                Act::Go
            });
            done.reply.ok();
            assert_eq!(times.get(), 2);
            let session = go(&world, &sign_in(ALICE, "owners-pass")).ok().at("accessJwt");
            assert_eq!(said(&world, &session), (ALICE.into(), true, false));
            assert_eq!(mark(&world, &did), None);
        }
    }
}

/// Runs this request to its end before the next batch.
fn meanwhile_nothing(world: &World, ask: &Ask) {
    let (mut job, server) = (ask.job(), world.server.clone());
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, Reads::Wait), Step::Answer(_)));
    }));
}

/// The other codes stay too, and one that confirms the address ends the time in which it can be changed with a session alone.
#[test]
fn the_same_address_ends_none_of_the_others() {
    let world = World::new();
    let (made, _, stolen) = someone(&world, "alice");
    let number = number_of(&world, &made);
    for method in [REQUEST_CONFIRMATION, REQUEST_SIGNATURE, REQUEST_DELETION] {
        go(&world, &Ask::poke(method).bearer(&stolen)).ok();
    }
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&stolen)).ok();
    let before = rows(&world, number, "");
    let code = {
        let net = world.net.lock().unwrap();
        let subject = text(&net.mails[0], "subject");
        subject.rsplit(' ').next().unwrap().to_string()
    };
    for _ in 0..20 {
        go(&world, &update(&stolen, ALICE, "")).ok();
    }
    assert!(rows(&world, number, "") == before && rows(&world, number, "m/").len() == 3);
    go(&world, &confirm(&stolen, ALICE, &code)).ok();
    go(&world, &update(&stolen, "mallory@elsewhere.example", "")).is(400, "TokenRequired", "confirmation token required");
}

/// A thief uses up all that a session can use up: mails, guesses, tries to sign in, and the account's state and name. The owner's code from before
/// still works after that, and so does one that they ask for afterwards.
#[test]
fn whatever_a_session_does_the_owner_gets_a_new_password() {
    for (is_confirmed, asks_before) in [(false, false), (false, true), (true, false), (true, true)] {
        let world = World::with(|config| config.has_rate_limits = true);
        let (made, did, stolen) = someone(&world, "alice");
        if is_confirmed {
            change(&world, &did, |account| account.confirmed = Some(1));
        }
        let (owner, thief) = ("192.0.2.1", "203.0.113.9");
        let owners = |ask: Ask| go(&world, &from(owner, ask));
        let thiefs = |ask: Ask| go(&world, &from(thief, ask));
        let mut code = String::new();
        if asks_before {
            owners(request_reset(ALICE)).ok();
            code = mailed(&world, "password reset");
        }

        // Mails, until there are no more
        for method in [REQUEST_CONFIRMATION, REQUEST_UPDATE, REQUEST_SIGNATURE, REQUEST_DELETION] {
            let ends: Vec<u16> = (0..8).map(|_| thiefs(Ask::poke(method).bearer(&stolen)).status).collect();
            assert_eq!(ends, [200, 200, 200, 200, 200, 429, 429, 429], "{method}");
        }
        // Guesses at each code
        let delete = format!(r#"{{"did":"{did}","password":"a guess","token":"{WRONG}"}}"#);
        for _ in 0..60 {
            let guesses = [
                confirm(&stolen, ALICE, WRONG),
                update(&stolen, "mallory@elsewhere.example", &token(WRONG)),
                update(&stolen, ALICE, &token(WRONG)),
                sign(&stolen, WRONG, ""),
                Ask::post("com.atproto.server.deleteAccount", &delete),
                reset(WRONG, "mallory-pass"),
            ];
            for guess in guesses {
                let reply: Reply = thiefs(guess);
                assert!([400, 401, 429].contains(&reply.status), "{}", reply.text());
            }
        }
        // The owner's name and password
        for name in ["alice.pds.test", "ALICE.pds.test", ALICE, &did] {
            let last = (0..31).map(|_| thiefs(sign_in(name, "a guess")).status).last();
            assert_eq!(last, Some(429));
        }
        // App passwords, of which none can be made
        let long = Ask::post(CREATE_APP_PASSWORD, &format!(r#"{{"name":"{}"}}"#, "x".repeat(1001))).bearer(&stolen);
        let ends: Vec<u16> = (0..102).map(|_| thiefs(long.clone()).status).collect();
        assert!(ends[..100].iter().all(|status| *status == 400) && ends[100..] == [429, 429]);
        // The address that it has. An owner whose address is confirmed is asked for a code.
        for _ in 0..30 {
            assert_eq!(thiefs(update(&stolen, ALICE, "")).status, if is_confirmed { 400 } else { 200 });
        }
        // What the account is, and what it is called
        thiefs(update(&stolen, ALICE, r#","emailAuthFactor":false"#)).ok();
        thiefs(Ask::post(DEACTIVATE, "{}").bearer(&stolen)).ok();
        thiefs(Ask::poke(ACTIVATE).bearer(&stolen)).ok();
        thiefs(Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"mallory.pds.test"}"#).bearer(&stolen)).ok();
        thiefs(Ask::post(DEACTIVATE, "{}").bearer(&stolen)).ok();
        // Mails for a new password, too, which takes no session
        for _ in 0..20 {
            thiefs(request_reset(ALICE));
        }

        if !asks_before {
            // A mail that a thief asked for a moment ago is as good, and it goes to the owner.
            owners(request_reset(ALICE)).ok();
            code = mailed(&world, "password reset");
        }
        owners(reset(&code, "owners-pass")).ok();
        is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
        let session = owners(sign_in(ALICE, "owners-pass")).ok().at("accessJwt");
        assert_eq!(said(&world, &session), (ALICE.into(), true, false));
        owners(Ask::poke(ACTIVATE).bearer(&session)).ok();
        // Nothing of what the thief used up is missing now.
        owners(Ask::post(CREATE_APP_PASSWORD, r#"{"name":"bot"}"#).bearer(&session)).ok();
        rest(&world);
        for method in [REQUEST_CONFIRMATION, REQUEST_UPDATE, REQUEST_SIGNATURE, REQUEST_DELETION] {
            let reply = owners(Ask::poke(method).bearer(&session)).ok();
            assert_eq!(reply.headers.get("ratelimit-remaining"), Some("4"), "{method}");
        }
    }
}

/// What a session can use up is what the owner needs next: mails, names and addresses. All of it begins anew with a new password, and whoever still has a
/// token from before can't use it up again.
#[test]
fn a_new_password_begins_the_counts_anew() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (_, did, stolen) = someone(&world, "alice");
    let methods = [REQUEST_CONFIRMATION, REQUEST_UPDATE, REQUEST_SIGNATURE, REQUEST_DELETION];
    let rename = |session: &str, name: &str| {
        let body = format!(r#"{{"handle":"{name}.pds.test"}}"#);
        go(&world, &Ask::post("com.atproto.identity.updateHandle", &body).bearer(session)).status
    };
    let use_up = |session: &str| {
        // The last of them puts it back.
        for email in ["a1@example.com", "a2@example.com", "a3@example.com", "a4@example.com", ALICE] {
            go(&world, &update(session, email, "")).ok();
            free_all(&world);
        }
        go(&world, &update(session, "a5@example.com", "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        for method in methods {
            let replies: Vec<u16> = (0..20).map(|_| go(&world, &Ask::poke(method).bearer(session)).status).collect();
            assert_eq!(replies, [[200; 5].as_slice(), &[429; 15]].concat(), "{method}");
        }
        let names: Vec<u16> = (0..12).map(|number| rename(session, &format!("mallory{number}"))).collect();
        assert_eq!(names, [[200; 10].as_slice(), &[429; 2]].concat());
        // It costs a thief nothing: a name that is too long takes no hash. The new password removes all app passwords, so the owner needs others.
        let too_long = Ask::post(CREATE_APP_PASSWORD, &format!(r#"{{"name":"{}"}}"#, "a".repeat(1001))).bearer(session);
        let made: Vec<u16> = (0..101).map(|_| go(&world, &too_long).status).collect();
        // The owner has made one already.
        assert!(made[..99].iter().all(|status| *status == 400) && made[100] == 429);
    };
    use_up(&stolen);
    for password in ["owners-pass", "owners-pass-2"] {
        rest(&world);
        go(&world, &request_reset(ALICE)).ok();
        go(&world, &reset(&mailed(&world, "password reset"), password)).ok();
        let session = go(&world, &sign_in(ALICE, password)).ok().at("accessJwt");
        // Whatever the old one may still do, it isn't counted with this.
        for method in methods {
            for _ in 0..20 {
                go(&world, &Ask::poke(method).bearer(&stolen));
            }
        }
        go(&world, &Ask::post(CREATE_APP_PASSWORD, r#"{"name":"phone"}"#).bearer(&session)).ok();
        go(&world, &Ask::post("com.atproto.server.revokeAppPassword", r#"{"name":"phone"}"#).bearer(&session)).ok();
        // The code for the password confirmed the address too, and a confirmed one doesn't change without another code.
        change(&world, &did, |account| account.confirmed = None);
        use_up(&session);
    }
}

/// Turning the second factor off without a code mails one, so it counts with the others of that kind, whichever way they come.
#[test]
fn a_mail_about_the_second_factor_counts() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let turn_off = |code: &str| go(&world, &update(&session, ALICE, &format!(r#","emailAuthFactor":false{code}"#)));
    // It is off, so this mails nothing and counts for nothing.
    for _ in 0..20 {
        turn_off("").ok();
    }
    change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    for _ in 0..3 {
        go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    }
    assert_eq!(mails(&world), 1);
    for sent in [2, 3] {
        age(&world, number, "m/update", 3 * MINUTE);
        // Each request counts once, however often it runs.
        world.server.store.standin_conflicts(3);
        turn_off("").is(400, "TokenRequired", "confirmation token required");
        assert_eq!(mails(&world), sent);
    }
    let code = mailed(&world, "email update");
    for _ in 0..3 {
        age(&world, number, "m/update", 3 * MINUTE);
        turn_off("").is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    }
    assert_eq!(mails(&world), 3);
    // A new password begins it anew here too.
    rest(&world);
    go(&world, &request_reset(ALICE)).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
    go(&world, &sign_in(ALICE, "owners-pass"));
    let body = format!(r#"{{"identifier":"{ALICE}","password":"owners-pass","authFactorToken":"{}"}}"#, mailed(&world, "sign-in"));
    let owners = go(&world, &Ask::post("com.atproto.server.createSession", &body)).ok().at("accessJwt");
    age(&world, number, "m/update", 3 * MINUTE);
    let turn_off = |code: &str| go(&world, &update(&owners, ALICE, &format!(r#","emailAuthFactor":false{code}"#)));
    turn_off("").is(400, "TokenRequired", "confirmation token required");
    assert_eq!(mails(&world), 6);
    // The code from before is there to be used all the same.
    assert_eq!(mailed(&world, "email update"), code);
    turn_off(&token(&code)).ok();
    assert!(!said(&world, &owners).2);
}

/// Each change of the account's state is one of the row that the new password needs too. Then the reset looks again, and if others come first too
/// often, the code is still good for the next try.
#[test]
fn a_state_that_changes_during_a_reset() {
    for (conflicts, status) in [(0, 200), (11, 200), (12, 503)] {
        let world = World::new();
        let (_, did, stolen) = someone(&world, "alice");
        go(&world, &request_reset(ALICE)).ok();
        let code = mailed(&world, "password reset");
        if conflicts == 0 {
            meanwhile(&world, &Ask::post(DEACTIVATE, "{}").bearer(&stolen));
        }
        world.server.store.standin_conflicts(conflicts);
        assert_eq!(go(&world, &reset(&code, "owners-pass")).status, status);
        let line = world.server.refusals.line(Instant::now(), true);
        assert!(line.is_none(), "{line:?}");
        if status != 200 {
            // Whoever causes these can cause many, so the log has their number.
            world.server.store.standin_conflicts(12);
            assert_eq!(go(&world, &reset(&code, "owners-pass")).status, status);
            let line = world.server.refusals.line(Instant::now(), true).unwrap();
            assert!(line.ends_with(": 1 (others kept changing the same rows first)"), "{line}");
            go(&world, &reset(&code, "owners-pass")).ok();
        }
        go(&world, &sign_in(ALICE, "owners-pass")).ok();
        assert_eq!(read(&world, &did).status(), if conflicts == 0 { Some("deactivated") } else { None });
    }
}

/// From now on somebody with this token changes the account before each batch that comes, as often as the store lets them. `seen` gets how each time ended.
fn storm(server: Arc<Server>, token: String, seen: Arc<Mutex<Vec<u16>>>) {
    let store = server.clone();
    store.store.standin_meanwhile(Box::new(move || {
        let count = seen.lock().unwrap().len();
        assert!(count < 100, "without an end");
        // The same once more would change nothing.
        let ask = Ask::post(DEACTIVATE, &format!(r#"{{"deleteAfter":"2030-01-01T00:00:{:02}.000Z"}}"#, count % 60)).bearer(&token);
        let (Step::Commit(_, response) | Step::Answer(response)) = alone(&server, &mut ask.job()) else { panic!("it needs something") };
        seen.lock().unwrap().push(response.status);
        storm(server, token, seen);
    }));
}

/// 900 connections did that in earnest, 40,000 times a second, and then a new password came too late nine times, and ended in a 503. So whoever needs no session goes
/// first after a while, and gets through however fast the others are.
#[test]
fn whoever_changes_the_account_all_the_time() {
    let world = World::new();
    let (made, did, stolen) = someone(&world, "alice");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let begins = || storm(world.server.clone(), stolen.clone(), seen.clone());
    let ends = |what: &str, status: u16| {
        world.server.store.standin_meanwhile(Box::new(|| ()));
        let seen = std::mem::take(&mut *seen.lock().unwrap());
        // Four times the others are first, and then they wait.
        assert_eq!(seen, [200, 200, 200, 200, 503], "{what}");
        assert_eq!(world.server.holds.count(), 0);
        // And then nobody waits any more.
        assert_eq!(go(&world, &Ask::post(DEACTIVATE, "{}").bearer(&stolen)).status, status);
        change(&world, &did, |account| account.deactivated = None);
    };
    begins();
    go(&world, &request_reset(ALICE)).ok();
    ends("the mail", 200);
    assert_eq!(mails(&world), 1);
    begins();
    let session = go(&world, &sign_in(ALICE, "alice-pass")).ok();
    ends("a sign-in", 200);
    begins();
    go(&world, &refresh(&session.at("refreshJwt"))).ok();
    ends("a refresh", 200);
    begins();
    go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
    ends("the new password", 400);
    is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
}

/// The moderation service may have an account here, and then its token is as good as a session of that one. But it goes first at everybody else's.
#[test]
fn whoever_changes_the_account_during_a_takedown() {
    let mut world = World::new();
    let (_, mods, session) = someone(&world, "mods");
    Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(crate::world::service(&mods));
    let (_, did, stolen) = someone(&world, "alice");
    let query = "aud=did:web:pds.test&lxm=com.atproto.admin.updateSubjectStatus";
    let token = go(&world, &Ask::get("com.atproto.server.getServiceAuth", query).bearer(&session)).ok().at("token");
    let mut take = super::status::order(&did, super::status::DOWN);
    take.headers.retain(|header| header.0 != "Authorization");
    let seen = Arc::new(Mutex::new(Vec::new()));
    storm(world.server.clone(), stolen, seen.clone());
    go(&world, &take.bearer(&token)).ok();
    world.server.store.standin_meanwhile(Box::new(|| ()));
    assert_eq!(*seen.lock().unwrap(), [200, 200, 200, 200, 503]);
    assert!(super::held::read(&world, &did).takedown.is_some() && world.server.holds.count() == 0);
}

/// Its sessions end between the look at the token and the one at the account's key. What such a request still gets is good for no longer than the session was, or a thief who keeps asking
/// would have the account's next hour too.
#[test]
fn a_token_that_comes_at_the_very_end_ends_too() {
    let mut between = 0;
    for is_app in [false, true] {
        for place in 1..5 {
            for has_password in [false, true] {
                let world = World::new();
                let (made, did, own) = someone(&world, "alice");
                app_password(&world, &did, "phone", "abcd-efgh-ijkl-mnop", false);
                let session = if is_app { go(&world, &sign_in(ALICE, "abcd-efgh-ijkl-mnop")).ok().at("accessJwt") } else { own };
                let ends = if has_password { super::rescue::set_password(&did, "owners-pass") } else { super::status::order(&did, super::status::UP) };
                let mut ends = ready(&world, &ends, has_password as usize);
                let (server, is_over) = (world.server.clone(), Arc::new(Mutex::new(false)));
                let over = is_over.clone();
                let hook = move || {
                    assert!(matches!(ends.run(&server, Reads::Wait), Step::Commit(..)));
                    *over.lock().unwrap() = true;
                };
                world.server.store.standin_after_view_of(number_of(&world, &made), place, Box::new(hook));
                let reply = go(&world, &Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:pds.test&lxm=com.atproto.repo.uploadBlob").bearer(&session));
                world.server.store.standin_after_view(1, Box::new(|| ()));
                if !*is_over.lock().unwrap() {
                    continue;
                }
                between += 1;
                if reply.status == 200 {
                    is_revoked(&world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&reply.at("token"))));
                } else {
                    is_revoked(&reply);
                }
            }
        }
    }
    assert!(between >= 8, "{between}");
}

/// What a mail says may be another thing a moment later. If that were another mail, a thief who changes it all the time could keep every code from coming, as
/// with app passwords, or with the account's name.
#[test]
fn a_mail_goes_out_once_whatever_happens_to_the_account() {
    let sign_in = sign_in("alice@example.com", "alice-pass");
    for conflicts in [0, 7, 12] {
        for (what, key) in [
            ("password reset", "m/reset"),
            ("email confirmation", "m/confirm"),
            ("email update", "m/update"),
            ("account deletion", "m/delete"),
            ("PLC update", "m/plc"),
            ("sign-in", "m/factor"),
        ] {
            let world = World::new();
            let (made, did, session) = someone(&world, "alice");
            change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
            let ask = match what {
                "password reset" => request_reset(ALICE),
                "sign-in" => sign_in.clone(),
                "email confirmation" => Ask::poke(REQUEST_CONFIRMATION).bearer(&session),
                "email update" => Ask::poke(REQUEST_UPDATE).bearer(&session),
                "account deletion" => Ask::poke(REQUEST_DELETION).bearer(&session),
                _ => Ask::poke(REQUEST_SIGNATURE).bearer(&session),
            };
            let mut count = 0;
            let mut ends = |ask: &Ask| {
                walk(&world, ask, |_, stop| {
                    count += 1;
                    if matches!(stop, Stop::Fetch(_)) {
                        // Before the mail is there
                        go(&world, &Ask::post(CREATE_APP_PASSWORD, &format!(r#"{{"name":"{count}"}}"#)).bearer(&session)).ok();
                        go(&world, &Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"mallory{count}.pds.test"}}"#)).bearer(&session)).ok();
                        world.server.store.standin_conflicts(conflicts);
                    }
                    Act::Go
                })
            };
            let walked = ends(&ask);
            assert_eq!(walked.names().iter().filter(|name| *name == "POST egress").count(), 1, "{what}: {:?}", walked.names());
            assert_eq!(mails(&world), 1);
            assert!(text(&world.net.lock().unwrap().mails[0], "text").contains("alice.pds.test"));
            let has_code = !rows(&world, number_of(&world, &made), key).is_empty();
            if conflicts < 12 {
                assert_eq!((walked.reply.status, has_code), (if what == "sign-in" { 401 } else { 200 }, true), "{what}");
            } else {
                assert_eq!((walked.reply.status, has_code), (503, false), "{what}");
            }
        }
    }
}

/// Nothing that we have needs so much, but if something does, the log says for whom, once a day.
#[test]
fn whoever_makes_us_give_up() {
    let world = World::new();
    let (made, did, _) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let is_first = |method: &str, did: &str, days: u64| world.server.limits.is_first(&format!("{method} gave up for {did}"), now_ms() + days * 24 * 3600 * 1000);
    let mut count = 0;
    let walked = walk(&world, &sign_in("alice.pds.test", "alice-pass"), |_, _| {
        count += 1;
        put(&world, number, vec![(b"p/".to_vec(), Some(quick_hash("alice-pass", &[count; 16]).into_bytes()))]);
        Act::Go
    });
    walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(walked.stops.len(), 8);
    let method = "com.atproto.server.createSession";
    assert_eq!([is_first(method, &did, 0), is_first(method, "did:web:b.zz", 0), is_first("com.atproto.server.deleteAccount", &did, 0)], [false, true, true]);
    assert!(is_first(method, &did, 2));
}
