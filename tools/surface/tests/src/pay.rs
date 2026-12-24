//! Every batch that is written for somebody costs points, whatever method made it. How many it costs is in `points` and `records`.

use crate::accounts::directory;
use crate::accounts::mails::{confirm, mailed, mails, request_reset, reset, rest, someone, update};
use crate::accounts::proxy::{self, services};
use crate::accounts::sessions::{app_password, go, refresh, sign_in};
use crate::accounts::steps::{Act, alone, change, fetched, rows, walk};
use crate::moving::{CAR, Elsewhere, IMPORT, notes};
use crate::oauth::{list, methods};
use crate::oauth::pushes::{APP, nonce, publish};
use crate::oauth::tokens::Caller;
use crate::points::Meter;
use crate::records::{NOTE, create, delete};
use crate::world::{Ask, Reply, World, reply};
use crate::yubikeys;
use server::{Auth, OAUTH, ROUTES, Route, Step, Verb, route_for};
use std::collections::BTreeSet;
use store::Reads;

const DEACTIVATE: &str = "com.atproto.server.deactivateAccount";
const ACTIVATE: &str = "com.atproto.server.activateAccount";
const RESERVE: &str = "com.atproto.server.reserveSigningKey";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";
const TOKEN: &str = "/oauth/token";
const REVOKE: &str = "/oauth/revoke";
const HOUR: &str = "5000;w=3600";

fn world() -> World {
    World::with(|config| config.has_rate_limits = true)
}

/// From another network each time, which has limits of its own.
fn from(ask: &Ask, number: usize) -> Ask {
    let mut ask = ask.clone();
    ask.ip = format!("2001:db8:{:x}:{:x}::1", number >> 16, number & 0xffff);
    ask
}

#[track_caller]
fn is_over(reply: &Reply, policy: &str) {
    reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!((reply.headers.get("ratelimit-policy"), reply.headers.get("ratelimit-remaining")), (Some(policy), Some("0")));
    assert!(reply.headers.get("retry-after").is_some());
}

fn submits(world: &World) -> u64 {
    world.server.store.standin_submits()
}

#[test]
fn a_loop_ends_wherever_it_comes_from() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    let deactivate = |after: u32| Ask::post(DEACTIVATE, &format!(r#"{{"deleteAfter":"{}-01-01T00:00:00.000Z"}}"#, 2030 + after)).bearer(&home.token);
    meter.spent();
    let before = submits(world);
    let events = world.events().len();
    // Whoever changes nothing writes nothing, and so it costs nothing.
    for number in 0..100 {
        go(world, &from(&deactivate(0), number)).ok();
    }
    assert_eq!((submits(world), world.events().len()), (before + 1, events + 1));
    // Each change costs a point, and nobody hears of one that is nobody's business.
    for number in 0..10 {
        go(world, &from(&deactivate(number as u32 + 1), number)).ok();
    }
    assert_eq!((submits(world), world.events().len()), (before + 11, events + 1));
    for number in 0..10 {
        go(world, &from(&Ask::poke(ACTIVATE).bearer(&home.token), number)).ok();
        go(world, &from(&deactivate(0), number)).ok();
    }
    go(world, &Ask::poke(ACTIVATE).bearer(&home.token)).ok();
    assert_eq!((submits(world), world.events().len()), (before + 32, events + 1 + 10 * 4 + 3));
    // Turning an account on again has points of its own.
    assert_eq!(meter.spent(), 21);

    meter.spend(1);
    let state = meter.state();
    let before = submits(world);
    for number in 0..10 {
        is_over(&go(world, &from(&deactivate(number as u32), number)), HOUR);
    }
    assert!(meter.state() == state && submits(world) == before);
}

#[test]
fn an_address_that_an_account_has_already() {
    let world = world();
    let (made, _, token) = someone(&world, "alice");
    let before = submits(&world);
    for number in 0..200 {
        go(&world, &from(&update(&token, "alice@example.com", ""), number)).ok();
    }
    assert_eq!(submits(&world), before);
    assert_eq!(go(&world, &refresh(&made.at("refreshJwt"))).ok().at("email"), "alice@example.com");
}

#[test]
fn the_same_token_again() {
    let world = world();
    let token = someone(&world, "alice").0.at("refreshJwt");
    let first = go(&world, &refresh(&token)).ok();
    let before = submits(&world);
    // Its answer may have been lost, so it leads to the same session.
    for number in 0..1100 {
        go(&world, &from(&refresh(&token), number)).ok();
    }
    assert_eq!(submits(&world), before);
    assert_eq!(go(&world, &refresh(&first.at("refreshJwt"))).status, 200);
    assert_eq!(submits(&world), before + 1);
}

/// Whoever has no points left for writing can still sign in, stay so, choose another password, and leave.
#[test]
fn sessions_have_points_of_their_own() {
    let meter = Meter::new();
    let world = &meter.home.world;
    let (mut last, _, _) = someone(world, "bob");
    let bob = world.server.store.account(&last.at("did")).unwrap();
    let write = |reply: &Reply| {
        let body = format!(r#"{{"repo":"{}","writes":[{}]}}"#, reply.at("did"), vec![create(NOTE, "a", "{}"); 800].join(","));
        world.ask(&Ask::post("com.atproto.repo.applyWrites", &body).bearer(&reply.at("accessJwt")))
    };
    for _ in 0..2 {
        assert_eq!(write(&last).status, 400);
    }
    is_over(&write(&last), HOUR);

    let sessions = || rows(world, bob, "s/").len();
    for number in 1..=200 {
        last = go(world, &from(&refresh(&last.at("refreshJwt")), number)).ok();
        assert_eq!(last.headers.get("ratelimit-remaining"), Some((200 - number).to_string().as_str()));
    }
    let count = sessions();
    is_over(&go(world, &refresh(&last.at("refreshJwt"))), "200;w=3600");
    assert_eq!(sessions(), count);
    // Whoever has only a session can't keep its owner from signing in, nor that one from staying so,
    let ask = sign_in("bob.pds.test", "bob-pass");
    let mut own = go(world, &from(&ask, 0)).ok();
    own = go(world, &refresh(&own.at("refreshJwt"))).ok();
    assert_eq!(own.headers.get("ratelimit-remaining"), Some("199"));
    for number in 1..200 {
        go(world, &from(&ask, number)).ok();
    }
    is_over(&go(world, &from(&ask, 200)), "200;w=3600");
    // nor from signing out.
    let before = submits(world);
    for reply in [&last, &own] {
        go(world, &Ask::poke("com.atproto.server.deleteSession").bearer(&reply.at("refreshJwt"))).ok();
    }
    assert_eq!(submits(world), before + 2);
    is_over(&write(&last), HOUR);

    // And nothing of that was at somebody else's cost.
    assert_eq!(meter.spent(), 0);
}

/// Uses up all sign-ins that somebody has with this password, and all renewals that its sessions have. `chains`: as many sessions as that takes.
fn use_up(world: &World, password: &str, chains: usize) {
    let ask = sign_in("bob.pds.test", password);
    let mut last: Vec<Reply> = (0..200).map(|number| go(world, &from(&ask, number)).ok()).collect();
    is_over(&go(world, &from(&ask, 200)), "200;w=3600");
    for chain in 0..chains {
        for number in 0..200 {
            last[chain] = go(world, &from(&refresh(&last[chain].at("refreshJwt")), number)).ok();
        }
        is_over(&go(world, &refresh(&last[chain].at("refreshJwt"))), "200;w=3600");
    }
}

fn renew(world: &World, password: &str) -> Reply {
    go(world, &request_reset("bob@example.com")).ok();
    go(world, &reset(&mailed(world, "password reset"), password))
}

/// Whoever knows the password can use up all sign-ins. Then a new one has others, or it would be no way to throw them out.
#[test]
fn a_new_password_has_sign_ins_of_its_own() {
    let world = world();
    let (_, did, _) = someone(&world, "bob");
    use_up(&world, "bob-pass", 3);
    // All sessions together have three times as many as each. There can be any number of them.
    let count = |password: &str| go(&world, &refresh(&go(&world, &sign_in("bob.pds.test", password)).ok().at("refreshJwt")));
    renew(&world, "another-pass").ok();
    assert_eq!(count("another-pass").ok().headers.get("ratelimit-remaining"), Some("199"));
    rest(&world);
    renew(&world, "a-third-pass").ok();
    let fourth = go(&world, &sign_in("bob.pds.test", "a-third-pass")).ok();
    let more = |world: &World, tokens: &[Reply]| {
        for (chain, reply) in tokens.iter().enumerate() {
            let mut last = go(world, &refresh(&reply.at("refreshJwt"))).ok();
            for number in 1..200 {
                last = go(world, &from(&refresh(&last.at("refreshJwt")), 1000 * chain + number)).ok();
            }
        }
    };
    more(&world, &(0..3).map(|_| go(&world, &sign_in("bob.pds.test", "a-third-pass")).ok()).collect::<Vec<_>>());
    is_over(&go(&world, &refresh(&fourth.at("refreshJwt"))), "600;w=3600");
    // The passwords of programs end with it. One that is made after that has others too.
    app_password(&world, &did, "phone", "aaaa-bbbb-cccc-dddd", false);
    use_up(&world, "aaaa-bbbb-cccc-dddd", 0);
    rest(&world);
    renew(&world, "a-fourth-pass").ok();
    assert_eq!(go(&world, &sign_in("bob.pds.test", "aaaa-bbbb-cccc-dddd")).status, 401);
    app_password(&world, &did, "phone", "aaaa-bbbb-cccc-dddd", false);
    count("aaaa-bbbb-cccc-dddd").ok();
    count("a-fourth-pass").ok();

    // So there are only a few new ones in a day.
    for number in 4..=5 {
        rest(&world);
        renew(&world, &format!("password-{number}")).ok();
    }
    rest(&world);
    is_over(&renew(&world, "one-more-pass"), "5;w=3600");
    go(&world, &sign_in("bob.pds.test", "password-5")).ok();
}

/// An app password can't use up what the owner's own has, nor what another has.
#[test]
fn programs_have_sign_ins_of_their_own() {
    let world = world();
    let (made, did, _) = someone(&world, "bob");
    let names = ["phone", "watch", "radio", "lamp"];
    let password = |name: &str| format!("{name:x<4.4}-bbbb-cccc-dddd");
    for name in names {
        app_password(&world, &did, name, &password(name), name == "watch");
    }
    let mut phone = go(&world, &sign_in("bob.pds.test", &password("phone"))).ok();
    for number in 0..199 {
        phone = go(&world, &from(&refresh(&phone.at("refreshJwt")), number)).ok();
    }
    // Another session of the same program doesn't have others.
    for number in 1..200 {
        go(&world, &from(&sign_in("bob.pds.test", &password("phone")), number)).ok();
    }
    let again = go(&world, &from(&sign_in("bob.pds.test", &password("phone")), 200));
    is_over(&again, "200;w=3600");
    phone = go(&world, &refresh(&phone.at("refreshJwt"))).ok();
    is_over(&go(&world, &refresh(&phone.at("refreshJwt"))), "200;w=3600");
    // All of them have three times as many, as there can be a hundred.
    for name in ["watch", "radio"] {
        use_up(&world, &password(name), 0);
    }
    is_over(&go(&world, &sign_in("bob.pds.test", &password("lamp"))), "600;w=3600");

    let own = go(&world, &sign_in("bob.pds.test", "bob-pass")).ok();
    assert_eq!(go(&world, &refresh(&made.at("refreshJwt"))).ok().headers.get("ratelimit-remaining"), Some("199"));
    let sign_out = |token: &str| go(&world, &Ask::poke("com.atproto.server.deleteSession").bearer(token)).ok();
    // What a program has ended isn't among them either.
    for token in [&phone, &own] {
        assert_eq!(sign_out(&token.at("refreshJwt")).headers.get("ratelimit-remaining"), Some("399"));
    }
}

/// Whoever goes on after an hour's limit doesn't lose the rest of the day. That the day's window is as it was is in limits.rs.
#[test]
fn what_the_hour_refuses_does_not_count_for_the_day() {
    let world = world();
    let (_, did, token) = someone(&world, "alice");
    let body = format!(r#"{{"repo":"{did}","writes":[{}]}}"#, vec![create(NOTE, "a", "{}"); 800].join(","));
    let write = |ask: usize| go(&world, &from(&Ask::post("com.atproto.repo.applyWrites", &body).bearer(&token), ask));
    for ask in 0..30 {
        let reply = write(ask);
        assert_eq!(reply.status, if ask < 2 { 400 } else { 429 });
        if ask >= 2 {
            is_over(&reply, HOUR);
        }
    }
    let mail = Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&token);
    for ask in 0..40 {
        let reply = go(&world, &from(&mail, ask));
        assert_eq!(reply.status, if ask < 5 { 200 } else { 429 });
        rest(&world);
    }
    is_over(&go(&world, &mail), "5;w=3600");
}

/// If nobody pays, that is a mistake here, and not something for all strangers to share.
#[test]
fn a_method_whose_batch_is_nobodys_has_to_say_who_pays() {
    // As if somebody had added one, and written nothing in pay.rs.
    let route: &'static Route = Box::leak(Box::new(Route { nsid: "com.example.server.reserve", ..*route_for(RESERVE) }));
    for has_rate_limits in [true, false] {
        let world = World::with(|config| config.has_rate_limits = has_rate_limits);
        let reply = world.finish(&mut Ask::post(RESERVE, "{}").job_of(route), Reads::Cached);
        reply.is(500, "InternalServerError", "Internal Server Error");
        assert_eq!(submits(&world), 0);
    }
}

#[test]
fn what_is_our_fault_costs_nothing() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    let file = Elsewhere::with(&home.did, &notes(0..2000)).file();
    let points = (file.len() - 20_000).div_ceil(20_000) as u32 + 1;
    let import = Ask::upload(IMPORT, CAR, &file).bearer(&home.token);
    meter.spent();
    // There is no room among those that wait, so nobody has looked at it.
    for _ in 0..30 {
        let mut job = import.job();
        job.run(&world.server, Reads::Cached);
        let refused = world.refused(&mut job);
        refused.is(503, "NotEnoughResources", "Not Enough Resources");
        assert_eq!(refused.headers.get("ratelimit-remaining"), Some("20"));
    }
    assert_eq!(meter.spent(), 0);
    // The store takes nothing.
    world.server.store.standin_full(true);
    for ask in [&import, &Ask::upload(UPLOAD, "a/b", b"hello").bearer(&home.token), &Ask::post(DEACTIVATE, "{}").bearer(&home.token)] {
        world.ask(ask).is(503, "NotEnoughResources", "Not Enough Resources");
    }
    assert_eq!(home.create(NOTE, "a", "{}").status, 503);
    world.server.store.standin_full(false);
    assert_eq!(meter.spent(), 0);
    let reply = world.ask(&import).ok();
    assert_eq!(reply.headers.get("ratelimit-remaining"), Some("19"));
    // It writes rows and a tree, which are more than the file.
    assert!((points..2 * points).contains(&meter.spent()));
    // The account's own requests came first each time, and each run was as much work as one that ends well.
    world.server.store.standin_conflicts(100);
    world.ask(&import).is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_conflicts(0);
    assert!(meter.spent() >= points);
    world.server.store.standin_conflicts(100);
    home.create(NOTE, "b", "{}").is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_conflicts(0);
    assert_eq!(meter.spent(), 3);
    // What is the client's fault isn't ours.
    assert_eq!(world.ask(&Ask::upload(IMPORT, CAR, &file[1..]).bearer(&home.token)).status, 400);
    assert_eq!(meter.spent(), points);
}

#[test]
fn an_upload_costs_a_point() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    let upload = Ask::upload(UPLOAD, "a/b", b"hello").bearer(&home.token);
    meter.spent();
    assert_eq!(world.ask(&upload).ok().headers.get("ratelimit-remaining"), Some("999"));
    assert_eq!(meter.spent(), 1);
    // A record names it, so the next upload of the same changes nothing.
    let cid = cbor::Cid::of(cbor::Codec::Raw, b"hello").to_text();
    let blob = format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"a/b","size":5}}"#);
    home.create(NOTE, "a", &format!(r#"{{"x":{blob}}}"#)).ok();
    assert_eq!(meter.spent(), 3);
    let before = submits(world);
    assert_eq!(world.ask(&upload).ok().headers.get("ratelimit-remaining"), Some("998"));
    assert_eq!((submits(world), meter.spent()), (before, 0));
    assert!(home.has_file(&cid));
    // Its file isn't even written if there are no points for its row.
    meter.spend(1);
    let mut job = Ask::upload(UPLOAD, "a/b", b"other").bearer(&home.token).job();
    let Step::Answer(response) = world.run(&mut job, Reads::Cached) else { panic!("it wants to keep the file") };
    is_over(&reply(response), HOUR);
    assert!(!home.has_file(&cbor::Cid::of(cbor::Codec::Raw, b"other").to_text()));
}

/// Nobody hears of something that the store then couldn't be told.
#[test]
fn the_point_is_there_before_others_are_asked() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    let ask = |number: u8| {
        let operation = directory::next(world, &home.did, &[("alsoKnownAs", directory::texts(&["at://alice.pds.test", &format!("https://{number}.zz")]))]);
        directory::submit(&home.token, &operation)
    };
    meter.spent();
    let walked = walk(world, &ask(1), |_, _| Act::Go);
    assert_eq!((walked.reply.status, walked.posts().len(), meter.spent()), (200, 1, 1), "{}", walked.reply.text());
    // The operation was refused. That it goes out was written before, so it isn't free.
    let refused = walk(world, &ask(2), |_, stop| if stop.is_post() { Act::Answer(fetched(400, "{}")) } else { Act::Go });
    assert!(refused.reply.status >= 400);
    assert_eq!(meter.spent(), 1);
    meter.spend(1);
    let walked = walk(world, &ask(3), |_, stop| {
        assert!(!stop.is_post(), "the directory gets an operation");
        Act::Go
    });
    is_over(&walked.reply, HOUR);
}

/// Whoever has no points left for writing still reads, also what comes from a service that we have to ask about first.
#[test]
fn a_question_costs_nothing() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    proxy::publish(world, "did:web:chat.zz", &proxy::entry("#bsky_chat", "https://chat.zz"));
    meter.spend(1);
    proxy::asked(world);
    let request = proxy::sent(world, &Ask::get("chat.bsky.convo.listConvos", "").bearer(&home.token).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"));
    assert_eq!(request.url, "https://chat.zz/xrpc/chat.bsky.convo.listConvos");
    assert_eq!(proxy::asked(world).len(), 1);
}

/// Mails are for whoever reads them, so they count where the server fails too.
#[test]
fn mails_have_points_of_their_own() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    meter.spend(1);
    let ask = Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&home.token);
    go(world, &ask).ok();
    let sent = mails(world);
    go(world, &confirm(&home.token, "alice@example.com", &mailed(world, "email confirmation"))).ok();
    rest(world);
    world.server.store.standin_full(true);
    for left in [3, 2, 1, 0] {
        let reply = go(world, &ask);
        assert_eq!((reply.status, reply.headers.get("ratelimit-remaining")), (503, Some(left.to_string().as_str())));
        rest(world);
    }
    world.server.store.standin_full(false);
    is_over(&go(world, &ask), "5;w=3600");
    assert_eq!(mails(world), sent + 4);
}

#[test]
fn what_strangers_write_has_an_end_for_all_of_them_together() {
    let world = world();
    let reserve = |number: usize| world.ask(&from(&Ask::post(RESERVE, "{}"), number));
    let alice = someone(&world, "alice").2;
    for number in 0..5000 {
        reserve(number).ok();
    }
    let before = submits(&world);
    is_over(&reserve(5000), HOUR);
    assert_eq!(submits(&world), before);
    // That is nothing to those who have an account.
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&alice)).ok();
    // And what the operator does costs nobody anything.
    for _ in 0..3 {
        world.ask(&Ask::post("com.atproto.server.createInviteCodes", r#"{"codeCount":2000,"useCount":1}"#).admin()).ok();
    }
}

#[test]
fn nothing_of_that_counts_without_limits() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let mut last = made;
    for number in 0..5100u32 {
        let method = if number % 2 == 0 { DEACTIVATE } else { ACTIVATE };
        assert_eq!(go(&world, &if number % 2 == 0 { Ask::post(method, "{}") } else { Ask::poke(method) }.bearer(&token)).status, 200);
        if number < 1100 {
            last = go(&world, &refresh(&last.at("refreshJwt"))).ok();
        }
    }
    assert_eq!(last.at("did"), did);
}

/// The one that comes to the store first has the point.
#[test]
fn two_at_once_with_one_point() {
    let meter = Meter::new();
    let (home, world) = (&meter.home, &meter.home.world);
    meter.spend(2);
    let before = submits(world);
    let (mut other, server) = (Ask::post(DEACTIVATE, r#"{"deleteAfter":"2030-01-01T00:00:00.000Z"}"#).bearer(&home.token).job(), world.server.clone());
    world.server.store.standin_meanwhile(Box::new(move || match alone(&server, &mut other) {
        Step::Answer(response) => assert_eq!(response.status, 429),
        _ => panic!("both have it"),
    }));
    go(world, &Ask::post(DEACTIVATE, "{}").bearer(&home.token)).ok();
    assert_eq!(submits(world), before + 1);
}

fn write(world: &World, did: &str, token: &str, method: &str, rest: &str) -> Reply {
    let body = format!(r#"{{"repo":"{did}"{rest}}}"#);
    world.ask(&Ask::post(&format!("com.atproto.repo.{method}"), &body).bearer(token))
}

/// Puts on the disk all that a session can with this method, and gives back how what comes after is refused.
fn fill(world: &World, did: &str, token: &str, method: &str) -> Reply {
    for number in 0..1001 {
        let ask = match method {
            // No more than so many may wait for a record.
            UPLOAD => Ask::upload(UPLOAD, "a/b", &[number as u8]),
            _ if method == IMPORT => Ask::upload(IMPORT, CAR, &Elsewhere::with(did, &notes(0..number % 2 + 1)).file()),
            _ => break,
        };
        let reply = world.ask(&from(&ask.bearer(token), number));
        if reply.status != 200 {
            return reply;
        }
    }
    let mut points = 2400;
    loop {
        // Too many at once are refused, and cost all the same.
        let (creates, deletes) = (vec![create(NOTE, "a", "{}"); points / 3], vec![delete(NOTE, "a"); points % 3]);
        let reply = write(world, did, token, method, &format!(r#","writes":[{}]"#, [creates, deletes].concat().join(",")));
        if reply.status == 429 {
            return reply;
        }
        assert_eq!(reply.headers.get("ratelimit-policy"), Some(HOUR));
        points = reply.headers.get("ratelimit-remaining").unwrap().parse::<usize>().unwrap().clamp(1, 2400);
    }
}

/// Somebody who moves an account sends or fetches thousands of files in a few minutes, and the tools go on without one that is refused. So files have windows of their own, one for each way,
/// and what else comes from that address goes on beside them. An app's are the usual ones, as its proofs cost us something.
#[test]
fn files_have_windows_of_their_own() {
    let world = world();
    let (_, did, _) = someone(&world, "alice");
    let describe = Ask::get("com.atproto.server.describeServer", "");
    let fetch = Ask::get("com.atproto.sync.getBlob", &format!("did={did}&cid=bafkreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a"));
    // It is refused for want of a session, and counts all the same.
    let send = Ask::upload(UPLOAD, "a/b", b"hello");
    for (ask, status) in [(&fetch, 400), (&send, 401)] {
        for number in 0..15_000 {
            assert_eq!(world.ask(ask).status, status, "{number}");
        }
        is_over(&world.ask(ask), "15000;w=300");
    }
    // The sign-up came from there too.
    for number in 1..3000 {
        assert_eq!(world.ask(&describe).status, 200, "{number}");
    }
    is_over(&world.ask(&describe), "3000;w=300");
}

/// So an owner with a new password deletes at once what a thief has posted, and nobody fills the disk by new passwords of their own.
#[test]
fn all_passwords_together_have_twice_as_much_room() {
    for (method, each, all) in [("applyWrites", HOUR, "10000;w=3600"), (UPLOAD, "1000;w=86400", "2000;w=86400"), (IMPORT, "20;w=3600", "40;w=3600")] {
        let world = world();
        let (_, did, stolen) = someone(&world, "bob");
        let spam = format!(r#","collection":"{NOTE}","rkey":"spam""#);
        write(&world, &did, &stolen, "createRecord", &format!(r#"{spam},"record":{{}},"validate":false"#)).ok();
        is_over(&fill(&world, &did, &stolen, method), each);
        for (password, policy) in [("another-pass", each), ("a-third-pass", all), ("a-fourth-pass", all)] {
            renew(&world, password).ok();
            rest(&world);
            let token = go(&world, &sign_in("bob.pds.test", password)).ok().at("accessJwt");
            let before = submits(&world);
            if password == "another-pass" && method == "applyWrites" {
                // The thief still tries, and that is nothing to the owner.
                write(&world, &did, &stolen, "deleteRecord", &spam).is(400, "ExpiredToken", "Token has been revoked");
                write(&world, &did, &token, "deleteRecord", &spam).ok();
                assert_eq!(submits(&world), before + 1);
            }
            is_over(&fill(&world, &did, &token, method), policy);
            // Three times as much isn't there, by whatever password.
            assert!(policy == each || submits(&world) == before);
        }
    }
}

/// What only passes something on, or gives an app a sealed text that comes back with it.
const WRITE_NOTHING: [&str; 4] =
    ["/oauth/par", "app.bsky.notification.registerPush", "app.bsky.notification.unregisterPush", "com.atproto.moderation.createReport"];

struct Writer {
    world: World,
    wrote: BTreeSet<String>,
}

impl Writer {
    /// This has to be a request that writes something, and somebody has to pay for that: `pay::submit` refuses what nobody pays for, with a 500.
    #[track_caller]
    fn sees(&mut self, name: &str, status: u16, one: impl FnOnce(&World) -> Reply) -> Reply {
        let before = submits(&self.world);
        let reply = one(&self.world);
        assert_eq!(reply.status, status, "{name}: {}", reply.text());
        assert!(submits(&self.world) > before, "{name} has written nothing");
        self.wrote.insert(name.to_string());
        reply
    }

    #[track_caller]
    fn asks(&mut self, ask: Ask) -> Reply {
        self.sees(&ask.nsid, 200, |world| go(world, &ask))
    }
}

/// Whoever adds a method has to say here how it writes, or that it doesn't.
#[test]
fn whatever_writes_has_somebody_who_pays() {
    let world = World::with(|config| {
        services(config);
        (config.has_oauth, config.has_rate_limits, config.has_pulls) = (true, true, true);
        config.yubico = yubikeys::yubico();
    });
    publish(&world, APP);
    let nonce = nonce(&world);
    let mut writer = Writer { world, wrote: BTreeSet::new() };
    let name = "com.atproto.server.createAccount";
    let made = writer.asks(Ask::post(name, r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#));
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let post = |method: &str, body: &str| Ask::post(&format!("com.atproto.{method}"), body).bearer(&token);
    let poke = |method: &str| Ask::poke(&format!("com.atproto.{method}")).bearer(&token);

    for (method, rest) in [
        ("applyWrites", format!(r#""writes":[{}]"#, create(NOTE, "a", "{}"))),
        ("createRecord", format!(r#""collection":"{NOTE}","rkey":"b","record":{{}},"validate":false"#)),
        ("putRecord", format!(r#""collection":"{NOTE}","rkey":"b","record":{{"x":1}},"validate":false"#)),
        ("deleteRecord", format!(r#""collection":"{NOTE}","rkey":"b""#)),
    ] {
        writer.asks(post(&format!("repo.{method}"), &format!(r#"{{"repo":"{did}",{rest}}}"#)));
    }
    writer.world.trust(&[&did]);
    writer.asks(Ask::post("at.hailey.cocoon.createAgent", "{}").bearer(&token));
    let upload = Ask::upload(UPLOAD, "a/b", b"hello").bearer(&token);
    writer.sees(UPLOAD, 200, |world| world.ask(&upload));
    writer.asks(Ask::upload(IMPORT, CAR, &Elsewhere::with(&did, &notes(0..3)).file()).bearer(&token));
    writer.asks(Ask::post("app.bsky.actor.putPreferences", r#"{"preferences":[{"$type":"app.bsky.a"}]}"#).bearer(&token));

    // In spaces
    let policy = r#"{"$type":"com.atproto.memberspace.policy","publicRead":true,"publicWrite":true}"#;
    let space = writer.asks(post("space.createSpace", &format!(r#"{{"spaceType":"com.example.forum","policy":{policy}}}"#))).at("space");
    for (method, rest) in [
        ("applyWrites", format!(r#""writes":[{}]"#, create(NOTE, "a", "{}").replace("com.atproto.repo.", "com.atproto.space."))),
        ("createRecord", format!(r#""collection":"{NOTE}","rkey":"b","record":{{}}"#)),
        ("putRecord", format!(r#""collection":"{NOTE}","rkey":"b","record":{{"x":1}}"#)),
        ("deleteRecord", format!(r#""collection":"{NOTE}","rkey":"b""#)),
        ("clearRecords", r#""x":1"#.to_string()),
        ("removeWriter", r#""x":1"#.to_string()),
    ] {
        writer.asks(post(&format!("space.{method}"), &format!(r#"{{"space":"{space}","repo":"{did}",{rest}}}"#)));
    }
    writer.asks(post("memberspace.putMembers", &format!(r#"{{"space":"{space}","members":[{{"did":"did:web:a.zz","read":true,"write":true}}]}}"#)));
    writer.asks(post("memberspace.removeMembers", &format!(r#"{{"space":"{space}","dids":["did:web:a.zz"]}}"#)));
    writer.asks(post("space.updateSpace", &format!(r#"{{"space":"{space}","policy":{policy}}}"#)));
    writer.world.net.lock().unwrap().syncers.push("https://syncer.zz".into());
    let holder = crate::spaces::any_key(curve::Curve::P256).public().to_did_key();
    writer.asks(Ask::post("com.atproto.space.authorizeSpaceSync", &format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"https://syncer.zz","token":"t"}}}}"#)));
    // From elsewhere, by service tokens
    let stranger = crate::accounts::steps::Stranger::new(&writer.world, "dora");
    let name = "com.atproto.space.notifyRepoUpdate";
    let body = format!(r#"{{"space":"{space}","repo":"{}","repoRev":"3kaaaaaaaaa2a","data":{{"$bytes":"{}"}}}}"#, stranger.did, "A".repeat(43));
    writer.asks(Ask::post(name, &body).bearer(&stranger.token_for(&did, name)));
    let name = "com.atproto.space.notifyCredentialsRevoked";
    let theirs = format!("at:space/{}/com.example.forum/x", stranger.did);
    writer.asks(post("space.createRecord", &format!(r#"{{"space":"{theirs}","repo":"{did}","collection":"{NOTE}","record":{{}}}}"#)));
    writer.asks(Ask::post(name, &format!(r#"{{"space":"{theirs}","credentials":["an id"]}}"#)).bearer(&stranger.token_for(&did, name)));
    writer.asks(post("space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)));
    for (name, file) in [("importSpaceMeta", methods::meta_file(&did)), ("importRepo", methods::repo_file(&did))] {
        writer.asks(Ask::upload(&format!("com.atproto.space.{name}"), methods::ARCHIVE, &file).bearer(&token));
    }

    writer.asks(poke("server.requestEmailConfirmation"));
    let code = mailed(&writer.world, "email confirmation");
    writer.asks(confirm(&token, "alice@example.com", &code));
    writer.asks(poke("server.requestEmailUpdate"));
    let code = mailed(&writer.world, "email update");
    writer.asks(update(&token, "alice@example.org", &format!(r#","token":"{code}""#)));
    writer.asks(poke("identity.requestPlcOperationSignature"));
    let code = mailed(&writer.world, "PLC update");
    writer.asks(directory::sign(&token, &code, ""));
    let operation = directory::next(&writer.world, &did, &[("alsoKnownAs", directory::texts(&["at://alice.pds.test", "https://a.zz"]))]);
    writer.asks(directory::submit(&token, &operation));
    writer.asks(post("identity.updateHandle", r#"{"handle":"alicia.pds.test"}"#));
    writer.asks(post("server.createAppPassword", r#"{"name":"phone"}"#));
    writer.asks(post("server.revokeAppPassword", r#"{"name":"phone"}"#));
    writer.asks(post("server.deactivateAccount", "{}"));
    // Its document names another server for a moment, and this one is to fetch the account from there.
    let theirs = format!(r##"{{"id":"{did}","service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"https://old.zz"}}]}}"##);
    let url = format!("https://plc.test/{}", did.replace(':', "%3A"));
    writer.world.net.lock().unwrap().pages.insert(url.clone(), Ok((200, theirs)));
    for name in ["startPull", "stopPull"] {
        writer.asks(Ask::poke(&format!("at.hailey.diamondback.{name}")).bearer(&token));
    }
    writer.world.net.lock().unwrap().pages.remove(&url);
    writer.asks(poke("server.activateAccount"));
    for name in ["reserveKemKey", "reserveSigningKey"] {
        writer.asks(Ask::post(&format!("com.atproto.server.{name}"), "{}"));
    }

    let app = |world: &World, step: &dyn Fn(Caller) -> Reply| step(Caller { world, ip: "192.0.2.1".into(), nonce: &nonce });
    let login = std::cell::Cell::new(None);
    writer.sees("/oauth/authorize", 303, |world| {
        app(world, &|caller| {
            let (reply, found) = caller.lets_in(&did, "alice-pass", "");
            login.set(found);
            reply
        })
    });
    let first = login.take().unwrap();
    writer.sees(TOKEN, 200, |world| app(world, &|caller| caller.begins(&first)));
    // A code in a mail, and its end, and that of the app
    change(&writer.world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let asks = writer.sees(list::PATH, 200, |world| list::seen_from(world, "192.0.2.1", &did, "alice-pass", ""));
    assert!(asks.text().contains("A code was mailed"));
    let code = mailed(&writer.world, "sign-in");
    let page = writer.sees(list::PATH, 200, |world| list::seen_from(world, "192.0.2.1", &did, "alice-pass", &code));
    writer.sees(list::END, 200, |world| list::end_from(world, "192.0.2.1", &page).unwrap());
    change(&writer.world, &did, |account| account.wants_code = false);
    let next = app(&writer.world, &|caller| {
        let (reply, found) = caller.lets_in(&did, "alice-pass", "");
        login.set(found);
        reply
    });
    assert_eq!(next.status, 303);
    let begun = app(&writer.world, &|caller| caller.begins(&login.take().unwrap()));
    let renewed = writer.sees(TOKEN, 200, |world| app(world, &|caller| caller.renews(&begun.at("refresh_token"))));
    writer.sees(REVOKE, 200, |world| app(world, &|caller| caller.gives_back(&renewed.at("refresh_token"))));

    writer.asks(refresh(&made.at("refreshJwt")));
    let known = Ask::post("com.atproto.identity.refreshIdentity", &format!(r#"{{"identifier":"{did}"}}"#));
    writer.asks(known.bearer(&made.at("accessJwt")));
    // A key, another one that needs a touch of the first, and its end
    let (mut first, mut second) = (yubikeys::new_key(&writer.world, 1), yubikeys::new_key(&writer.world, 2));
    let page = yubikeys::shown_to(&writer.world, &did, "alice-pass", "");
    writer.sees(yubikeys::ADD, 200, |world| yubikeys::add(world, &yubikeys::ticket(&page), &first.touch(), ""));
    let page = writer.sees(yubikeys::PATH, 200, |world| yubikeys::shown_to(world, &did, "alice-pass", &first.touch()));
    let mut page = writer.sees(yubikeys::ADD, 200, |world| yubikeys::add(world, &yubikeys::ticket(&page), &second.touch(), ""));
    for key in [&first, &second] {
        page = writer.sees(yubikeys::REMOVE, 200, |world| yubikeys::remove(world, &yubikeys::ticket(&page), key));
    }
    writer.asks(request_reset("alice@example.org"));
    let code = mailed(&writer.world, "password reset");
    writer.asks(reset(&code, "another-pass"));
    let made = writer.asks(sign_in(&did, "another-pass"));
    writer.asks(Ask::poke("com.atproto.server.requestAccountDelete").bearer(&made.at("accessJwt")));
    let code = mailed(&writer.world, "account deletion");
    writer.asks(Ask::poke("com.atproto.server.deleteSession").bearer(&made.at("refreshJwt")));
    let body = format!(r#"{{"did":"{did}","password":"another-pass","token":"{code}"}}"#);
    writer.asks(Ask::post("com.atproto.server.deleteAccount", &body));

    let all = ROUTES.iter().chain(&OAUTH).filter(|route| route.verb == Verb::Post && !matches!(route.auth, Auth::Admin | Auth::Moderator));
    let rest: Vec<&str> = all.map(|route| route.nsid).filter(|name| !writer.wrote.contains(*name)).collect::<BTreeSet<&str>>().into_iter().collect();
    assert_eq!(rest, WRITE_NOTHING, "say how these write");
}

/// They count with the uploads of the session that had the token made, and end with it. So a thief who got one keeps nobody from anything after a new password.
#[test]
fn a_services_uploads_count_with_the_password_that_there_is() {
    let world = world();
    let (_, did, token) = someone(&world, "bob");
    let made = |token: &str| {
        let ask = Ask::get("com.atproto.server.getServiceAuth", &format!("aud={}&lxm={UPLOAD}", world.server.config.did)).bearer(token);
        go(&world, &ask).ok().at("token")
    };
    let upload = |token: &str, name: &str| world.ask(&Ask::upload(UPLOAD, "a/b", name.as_bytes()).bearer(token));
    let left = |token: &str, name: &str| upload(token, name).ok().headers.get("ratelimit-remaining").unwrap().parse::<u32>().unwrap();
    let old = made(&token);
    assert_eq!([left(&token, "a"), left(&old, "b"), left(&token, "c")], [999, 998, 997]);
    renew(&world, "another-pass").ok();
    let own = go(&world, &sign_in(&did, "another-pass")).ok().at("accessJwt");
    let new = made(&own);
    for from_before in [&token, &old] {
        upload(from_before, "g").is(400, "ExpiredToken", "Token has been revoked");
    }
    assert_eq!([left(&own, "d"), left(&new, "e"), left(&own, "f")], [999, 998, 997]);
}

/// Whoever writes past `pay::submit` would write for nothing.
#[test]
fn batches_go_to_the_store_in_one_place() {
    // Where the sources are is up to the script that runs the tests (tools/surface/check.sh).
    let root = std::env::current_exe().unwrap().ancestors().map(|folder| folder.join("crates")).find(|folder| folder.join("server/src").is_dir()).unwrap();
    let mut found = Vec::new();
    let mut folders: Vec<std::path::PathBuf> = std::fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().path().join("src")).collect();
    let mut count = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            count += 1;
            let name = path.strip_prefix(&root).unwrap().to_str().unwrap().to_string();
            if name.starts_with("store/") {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let code = line.split("//").next().unwrap();
                if code.contains(".submit(") && !code.contains("self.submit(") || code.contains("Store::submit") {
                    found.push(format!("{name}: {}", code.trim()));
                }
            }
        }
    }
    found.sort();
    assert!(count > 100, "{count}");
    // A repository that comes as a whole has a batch too, which goes through `pay::submit_files`.
    assert_eq!(found, [
        "server/src/large.rs: match coming.load.submit(batch, &WATCHED) {",
        "server/src/pay.rs: let ticket = large.submit(server, batch).map_err(|halted| match halted {",
        "server/src/pay.rs: let ticket = server.store.submit(batch).map_err(Unwritten::Store)?;",
        "server/src/pay.rs: server.store.submit(batch)",
        // `diamondback restore`, before there is a server. Nobody has asked for that but the operator.
        "server/src/restored.rs: match store.submit(all.clone()) {",
    ]);
}
