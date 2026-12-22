//! Who goes before strangers where passwords are hashed, and who comes after all others. Nobody hears of it, so these ask the job.

use super::deletion::delete;
use super::invites::invite;
use super::mails::{mailed, request_reset, reset, rest};
use super::sessions::{app_password, go, number_of, refresh, sign_in};
use super::steps::{Act, change, put, quick_hash, ready, row, rows, walk};
use crate::world::{Ask, World, client, now_ms};
use cbor::{Limits, Value};
use server::Step;
use store::Reads;

const HOUR: u64 = 60 * 60 * 1000;
/// Where Alice signs up, somebody else in the same network, and other networks.
const HOME: &str = "198.51.100.7";
const NEXT_DOOR: &str = "198.51.100.200";
const AWAY: &str = "198.51.101.7";
const FAR: &str = "203.0.113.7";

fn from(ip: &str, mut ask: Ask) -> Ask {
    ask.ip = ip.to_string();
    ask
}

/// As whom this request goes before strangers when its password is to be hashed.
#[track_caller]
fn first_as(world: &World, ask: &Ask) -> Option<String> {
    let (mut job, mut reads) = (ask.job(), Reads::Cached);
    loop {
        match job.run(&world.server, reads) {
            Step::Hash(_) => return job.trusted().map(str::to_string),
            Step::Cold => reads = Reads::Wait,
            Step::Answer(response) => panic!("nothing is hashed: {}", response.status),
            _ => panic!("nothing is hashed"),
        }
    }
}

/// Those of these addresses from where somebody goes before strangers.
fn known<'a>(world: &World, name: &str, ips: &[&'a str]) -> Vec<&'a str> {
    ips.iter().copied().filter(|ip| first_as(world, &from(ip, sign_in(name, "anything"))).is_some()).collect()
}

fn alice(world: &World) -> (String, u32, crate::world::Reply) {
    let made = go(world, &from(HOME, Ask::post("com.atproto.server.createAccount", r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#))).ok();
    (made.at("did"), number_of(world, &made), made)
}

/// What the row says: the password that it is for, and each network with its day.
fn seen(world: &World, number: u32) -> (i64, Vec<(i64, i64)>) {
    let Ok(map) = cbor::decode(&row(world, number, b"j/").unwrap(), &Limits::RECORD) else { panic!() };
    let (Some(Value::Int(password)), Some(Value::Array(all))) = (map.get("password"), map.get("seen")) else { panic!() };
    let number = |value: &Value| if let Value::Int(number) = value { *number } else { panic!() };
    (*password, all.chunks(2).map(|pair| (number(&pair[0]), number(&pair[1]))).collect())
}

/// Makes all of it so many days older.
pub fn age(world: &World, number: u32, days: i64) {
    let (password, all) = seen(world, number);
    let all = all.into_iter().flat_map(|(network, day)| [Value::Int(network), Value::Int(day - days)]).collect();
    let mut value = Vec::new();
    cbor::encode(&cbor::map(vec![("password".into(), Value::Int(password)), ("seen".into(), Value::Array(all))]).unwrap(), &mut value);
    put(world, number, vec![(b"j/".to_vec(), Some(value))]);
}

#[test]
fn whoever_was_there_before() {
    let world = World::new();
    let (did, number, _) = alice(&world);
    // Whatever name is written, and whatever password.
    for name in ["alice.pds.test", "ALICE.pds.test", "alice@example.com", did.as_str()] {
        assert_eq!(first_as(&world, &from(NEXT_DOOR, sign_in(name, "wrong"))).as_deref(), Some(did.as_str()));
        assert_eq!(first_as(&world, &from(AWAY, sign_in(name, "alice-pass"))), None);
    }
    for name in ["nobody.pds.test", "nobody@example.com", "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", ""] {
        assert!(known(&world, name, &[HOME, AWAY]).is_empty());
    }
    // Another account's owner is a stranger there.
    go(&world, &from(AWAY, Ask::post("com.atproto.server.createAccount", r#"{"handle":"bob.pds.test","email":"bob@example.com","password":"bob-pass"}"#))).ok();
    assert_eq!((known(&world, "bob.pds.test", &[HOME, AWAY]), known(&world, &did, &[HOME, AWAY])), (vec![AWAY], vec![HOME]));

    // A wrong password brings nobody in, nor does an app's.
    app_password(&world, &did, "phone", "phone-pass", true);
    assert_eq!(go(&world, &from(AWAY, sign_in(&did, "wrong"))).status, 401);
    go(&world, &from(AWAY, sign_in(&did, "phone-pass"))).ok();
    assert_eq!((known(&world, &did, &[HOME, AWAY]), seen(&world, number).1.len()), (vec![HOME], 1));
    go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
    assert_eq!(known(&world, &did, &[HOME, NEXT_DOOR, AWAY, FAR]), [HOME, NEXT_DOOR, AWAY]);
    // It's written once a day.
    let before = seen(&world, number);
    go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
    go(&world, &from(HOME, sign_in(&did, "alice-pass"))).ok();
    assert!(seen(&world, number) == before);

    // 64 bits of an IPv6 address
    let six = ["2001:db8:1:1::7", "2001:db8:1:1:ffff::1", "2001:db8:1:2::7"];
    assert!(known(&world, &did, &six).is_empty());
    go(&world, &from(six[0], sign_in(&did, "alice-pass"))).ok();
    assert_eq!(known(&world, &did, &six), six[..2]);

    // The row says nothing about where that is. Two accounts in one network have different ones.
    let text = String::from_utf8_lossy(&row(&world, number, b"j/").unwrap()).into_owned();
    assert!(!text.contains("198.51") && !text.contains("2001"));
    let bobs = world.server.store.accounts_after(None, 9).iter().map(|account| account.0).find(|other| *other != number).unwrap();
    assert!(seen(&world, number).1.iter().all(|one| seen(&world, bobs).1.iter().all(|other| one.0 != other.0)));
}

#[test]
fn how_long_and_how_many() {
    let world = World::new();
    let (did, number, made) = alice(&world);
    age(&world, number, 29);
    assert_eq!(known(&world, &did, &[HOME]), [HOME]);
    age(&world, number, 1);
    assert!(known(&world, &did, &[HOME]).is_empty());
    // Eight networks, and the one that was used longest ago makes room for the next.
    let away = |number: usize| format!("203.0.{number}.1");
    for other in 0..8 {
        go(&world, &from(&away(other), sign_in(&did, "alice-pass"))).ok();
    }
    age(&world, number, 2);
    go(&world, &from(&away(0), sign_in(&did, "alice-pass"))).ok();
    assert_eq!(seen(&world, number).1.len(), 8);
    go(&world, &from(HOME, sign_in(&did, "alice-pass"))).ok();
    let all: Vec<String> = (0..8).map(away).chain([HOME.to_string()]).collect();
    let is_known = |ip: &String| !known(&world, &did, &[ip.as_str()]).is_empty();
    assert_eq!(all.iter().map(is_known).collect::<Vec<_>>(), [true, false, true, true, true, true, true, true, true]);
    assert_eq!(seen(&world, number).1.len(), 8);

    // Whoever goes on with a session from there is still there. From elsewhere a session doesn't count, as it may be a stolen one.
    let first = go(&world, &from(FAR, refresh(&made.at("refreshJwt")))).ok();
    assert!(known(&world, &did, &[FAR]).is_empty());
    age(&world, number, 20);
    app_password(&world, &did, "phone", "phone-pass", true);
    let phone = go(&world, &from(HOME, sign_in(&did, "phone-pass"))).ok();
    go(&world, &from(HOME, refresh(&phone.at("refreshJwt")))).ok();
    let days = |world: &World| seen(world, number).1.iter().map(|one| now_ms() as i64 / (24 * HOUR as i64) - one.1).collect::<Vec<_>>();
    assert_eq!(days(&world), [22, 22, 22, 22, 22, 22, 20, 20]);
    let next = go(&world, &from(HOME, refresh(&first.at("refreshJwt")))).ok();
    assert_eq!(days(&world), [22, 22, 22, 22, 22, 22, 20, 0]);
    let before = seen(&world, number);
    go(&world, &from(HOME, refresh(&next.at("refreshJwt")))).ok();
    assert!(seen(&world, number) == before);
    // Those that don't count any more go with the next that is written.
    age(&world, number, 10);
    go(&world, &from(FAR, sign_in(&did, "alice-pass"))).ok();
    assert_eq!(days(&world), [10, 0]);

    // A row that can't be read is none.
    for damaged in [b"\xa0".as_slice(), b"\xa2dseen\x81\x01hpassword\x01", b"x"] {
        put(&world, number, vec![(b"j/".to_vec(), Some(damaged.to_vec()))]);
        assert!(known(&world, &did, &[HOME]).is_empty());
    }
    go(&world, &from(HOME, sign_in(&did, "alice-pass"))).ok();
    assert_eq!(known(&world, &did, &[HOME]), [HOME]);
}

/// Whoever has a code from the mail is no stranger, nor are they when they sign in with what they have chosen. All others from before are.
#[test]
fn a_new_password_by_mail() {
    let world = World::new();
    let (did, number, _) = alice(&world);
    go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
    go(&world, &from(FAR, request_reset("alice@example.com"))).ok();
    let code = mailed(&world, "password reset");
    assert_eq!(first_as(&world, &from(FAR, reset(&code, "new-pass"))), Some(did.clone()));
    // Nothing is hashed for a wrong one.
    walk(&world, &from(FAR, reset("AAAAA-AAAAA", "new-pass")), |_, _| panic!("a password is hashed")).reply.is(400, "InvalidToken", "Token is invalid");
    assert_eq!(known(&world, &did, &[HOME, AWAY, FAR]), [HOME, AWAY]);
    go(&world, &from(FAR, reset(&code, "new-pass"))).ok();
    assert_eq!((known(&world, &did, &[HOME, AWAY, FAR]), seen(&world, number).1.len()), (vec![FAR], 1));
    go(&world, &from(HOME, sign_in(&did, "new-pass"))).ok();
    assert_eq!(known(&world, &did, &[HOME, AWAY, FAR]), [HOME, FAR]);
    // Nor does any other new password leave them, whoever sets it.
    put(&world, number, vec![(b"p/".to_vec(), Some(quick_hash("another", &[1; 16]).into_bytes()))]);
    assert!(known(&world, &did, &[HOME, AWAY, FAR]).is_empty());
}

/// The operator goes before strangers too, but is no owner: nobody comes from anywhere that we know until somebody signs in with that password.
#[test]
fn a_new_password_from_the_operator() {
    let world = World::new();
    let (did, _, _) = alice(&world);
    go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
    let ask = from(FAR, Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{did}","password":"new-pass"}}"#)).admin());
    assert!(first_as(&world, &ask).is_some_and(|name| name != did));
    go(&world, &ask).ok();
    assert!(known(&world, &did, &[HOME, AWAY, FAR]).is_empty());
    go(&world, &from(HOME, sign_in(&did, "new-pass"))).ok();
    assert_eq!(known(&world, &did, &[HOME, AWAY, FAR]), [HOME]);
}

/// It comes from somewhere else while the old one is hashed for somebody whom we know. Then the new one has to be, and for that they are a stranger.
#[test]
fn a_new_password_while_the_old_one_is_hashed() {
    let world = World::new();
    let (did, _, _) = alice(&world);
    go(&world, &request_reset("alice@example.com")).ok();
    let mut job = ready(&world, &from(HOME, sign_in(&did, "alice-pass")), 1);
    assert_eq!(job.trusted(), Some(did.as_str()));
    go(&world, &from(AWAY, reset(&mailed(&world, "password reset"), "new-pass"))).ok();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Hash(_)));
    assert_eq!(job.trusted(), None);
}

#[test]
fn whoever_has_an_invite_code() {
    for is_required in [true, false] {
        let world = World::with(|config| config.invite_required = is_required);
        invite(&world, "one", 1, false, "admin");
        let ask = |code: &str| Ask::post("com.atproto.server.createAccount", &format!(r#"{{"handle":"bob.pds.test","email":"bob@example.com","password":"bob-pass"{code}}}"#));
        assert_eq!(first_as(&world, &ask(r#","inviteCode":"one""#)).as_deref(), Some("invite one"));
        if !is_required {
            assert_eq!(first_as(&world, &ask("")), None);
        }
    }
}

/// It takes a password, a code from a mail and nothing else. A stranger can send any.
#[test]
fn whoever_deletes_an_account() {
    let world = World::new();
    let (did, _, _) = alice(&world);
    assert_eq!(first_as(&world, &from(NEXT_DOOR, delete(&did, "wrong", "AAAAA-AAAAA"))), Some(did.clone()));
    assert_eq!(first_as(&world, &from(AWAY, delete(&did, "alice-pass", "AAAAA-AAAAA"))), None);
}

/// Who isn't let in yet, or only to appeal.
#[test]
fn not_with_the_password_alone() {
    let world = World::new();
    let (did, number, _) = alice(&world);
    change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let with = |code: &str| from(AWAY, Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{did}","password":"alice-pass","authFactorToken":"{code}"}}"#)));
    go(&world, &with("")).is(401, "AuthFactorTokenRequired", "A sign in code has been sent to your email address");
    go(&world, &with("AAAAA-AAAAA")).is(400, "InvalidToken", "Token is invalid");
    assert!(known(&world, &did, &[AWAY]).is_empty());
    go(&world, &with(&mailed(&world, "sign-in"))).ok();
    assert_eq!(known(&world, &did, &[HOME, AWAY]), [HOME, AWAY]);
    rest(&world);

    change(&world, &did, |account| (account.wants_code, account.takedown, account.epoch) = (false, Some("x".into()), 1));
    let before = rows(&world, number, "");
    let appeal = format!(r#"{{"identifier":"{did}","password":"alice-pass","allowTakendown":true}}"#);
    go(&world, &from(FAR, Ask::post("com.atproto.server.createSession", &appeal))).ok();
    assert!(rows(&world, number, "") == before);
    // Nor is anybody known there meanwhile.
    assert!(known(&world, &did, &[HOME, AWAY, FAR]).is_empty());
    assert_eq!(first_as(&world, &from(HOME, delete(&did, "alice-pass", "AAAAA-AAAAA"))), None);
    // When that is over, the password is still the same, and so are the places where it was right.
    change(&world, &did, |account| (account.takedown, account.epoch) = (None, 2));
    assert_eq!(known(&world, &did, &[HOME, AWAY, FAR]), [HOME, AWAY]);
}

/// Whoever sends wrong passwords again and again comes after all others, whosever they are meant to be.
#[test]
fn an_address_that_is_often_wrong() {
    for has_limits in [true, false] {
        let world = World::with(|config| config.has_rate_limits = has_limits);
        let (did, _, _) = alice(&world);
        app_password(&world, &did, "phone", "phone-pass", true);
        let limits = &world.server.limits;
        let is_last = |ip: &str| limits.is_often_wrong(client(ip), now_ms());
        for ask in [sign_in(&did, "wrong"), sign_in("nobody.pds.test", "x"), sign_in("", ""), delete(&did, "wrong", "x")] {
            assert_eq!(go(&world, &from(AWAY, ask)).status, 401);
        }
        // What is right doesn't count, and takes nothing back. Nor does what nobody has looked at.
        go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
        go(&world, &from(AWAY, sign_in(&did, "phone-pass"))).ok();
        walk(&world, &from(AWAY, sign_in(&did, "wrong")), |_, _| Act::Refuse).reply.is(503, "NotEnoughResources", "Not Enough Resources");
        assert!(!is_last(AWAY));
        assert_eq!(go(&world, &from(AWAY, sign_in(&did, "wrong"))).status, 401);
        assert!(is_last(AWAY) && !is_last("198.51.101.8") && !is_last(HOME));
        // Nobody is refused for that, and whom we know stays so.
        assert_eq!(known(&world, &did, &[AWAY]), [AWAY]);
        go(&world, &from(AWAY, sign_in(&did, "alice-pass"))).ok();
        assert!(is_last(AWAY));
        // An hour after the first
        assert!(!limits.is_often_wrong(client(AWAY), now_ms() + HOUR + 1000));

        // All of a network of IPv6
        for part in 0..5 {
            assert!(!is_last("2001:db8:1:9::1"));
            assert_eq!(go(&world, &from(&format!("2001:db8:1:{part}::1"), sign_in(&did, "wrong"))).status, 401);
        }
        assert!(is_last("2001:db8:1:9::1") && !is_last("2001:db8:2:1::1"));
    }
}
