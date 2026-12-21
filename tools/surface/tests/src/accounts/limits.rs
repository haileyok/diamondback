//! Rate limits as clients see them.

use super::credentials::change_key;
use super::steps::{Act, Stranger, walk};
use crate::world::{Ask, Reply, World, now_ms};
use curve::Curve;
use server::{Auth, Verb};

const SIGN_IN: &str = "com.atproto.server.createSession";
const CREATE: &str = "com.atproto.server.createAccount";
const DESCRIBE: &str = "com.atproto.server.describeServer";

fn world() -> World {
    World::with(|config| config.has_rate_limits = true)
}

fn sign_in(identifier: &str, ip: &str) -> Ask {
    let mut ask = Ask::post(SIGN_IN, &format!(r#"{{"identifier":"{identifier}","password":"wrong"}}"#));
    ask.ip = ip.into();
    ask
}

fn go(world: &World, ask: &Ask) -> Reply {
    walk(world, ask, |_, _| Act::Go).reply
}

fn header(reply: &Reply, name: &str) -> String {
    reply.headers.get(name).unwrap_or("").to_string()
}

#[track_caller]
fn is_over(reply: &Reply, most: u32, window: u64) {
    reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!(header(reply, "ratelimit-limit"), most.to_string());
    assert_eq!(header(reply, "ratelimit-remaining"), "0");
    assert_eq!(header(reply, "ratelimit-policy"), format!("{most};w={window}"));
    let reset: u64 = header(reply, "ratelimit-reset").parse().unwrap();
    let wait: u64 = header(reply, "retry-after").parse().unwrap();
    let now = now_ms() / 1000;
    assert!(reset <= now + window && reset + 60 >= now + window, "{reset}");
    assert!(wait <= window && wait + 60 >= window, "{wait}");
}

#[test]
fn thirty_tries_for_each_identifier() {
    let world = world();
    go(&world, &Ask::post(CREATE, r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#)).ok();
    for number in 1..=30 {
        // However it is written, and however often the job runs
        let name = if number % 2 == 0 { "alice.pds.test" } else { "Alice.PDS.test" };
        if number % 5 == 0 {
            world.server.store.standin_cold(0);
        }
        let reply = go(&world, &sign_in(name, "192.0.2.7"));
        reply.is(401, "AuthenticationRequired", "Invalid identifier or password");
        assert_eq!(header(&reply, "ratelimit-remaining"), (30 - number).to_string());
        assert_eq!(header(&reply, "ratelimit-policy"), "30;w=300");
        assert_eq!(header(&reply, "retry-after"), "");
    }
    // Now nothing is hashed any more, not even the right password.
    let mut right = Ask::post(SIGN_IN, r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#);
    right.ip = "192.0.2.7".into();
    let walked = walk(&world, &right, |_, _| panic!("it asks for something"));
    is_over(&walked.reply, 30, 300);
    // Others aren't kept out by that.
    right.ip = "192.0.2.8".into();
    go(&world, &right).ok();
    assert_eq!(go(&world, &sign_in("bob.pds.test", "192.0.2.7")).status, 401);
}

#[test]
fn sign_ups_of_one_client() {
    let world = world();
    let ask = Ask::post(CREATE, r#"{"handle":"alice.pds.test","email":""}"#);
    for number in 1..=100 {
        let reply = go(&world, &ask);
        reply.is(400, "InvalidRequest", "Email is required");
        assert_eq!(header(&reply, "ratelimit-remaining"), (100 - number).to_string());
    }
    is_over(&go(&world, &ask), 100, 300);
    // A body that isn't one doesn't get as far as that, and neither do bad credentials.
    assert_eq!(go(&world, &Ask::post(CREATE, "{")).status, 400);
    assert_eq!(go(&world, &ask.clone().bearer("x")).status, 401);
    let mut other = ask.clone();
    other.ip = "192.0.2.99".into();
    assert_eq!(go(&world, &other).status, 400);
}

#[test]
fn everything_that_one_client_asks() {
    let world = world();
    let stranger = Stranger::new(&world, "alice");
    let ask = |method: &str, ip: &str| {
        let mut ask = Ask::get(method, "");
        ask.ip = ip.into();
        ask
    };
    // Every method counts, and every address in a client's network. What is refused does too.
    for number in 1..=2999 {
        let method = ["com.atproto.server.getSession", DESCRIBE][number % 2];
        let reply = world.ask(&ask(method, &format!("2001:db8::{number:x}")));
        if method == DESCRIBE {
            assert_eq!(header(&reply, "ratelimit-remaining"), (3000 - number).to_string());
            assert_eq!(header(&reply, "ratelimit-policy"), "3000;w=300");
        } else {
            assert_eq!(reply.status, 401);
        }
    }
    world.ask(&ask(DESCRIBE, "2001:db8::")).ok();
    is_over(&world.ask(&ask(DESCRIBE, "2001:db8::")), 3000, 300);
    // Nobody is asked for the key of whoever is over it.
    let mut create = Ask::post(CREATE, "{}").bearer(&stranger.token(CREATE));
    create.ip = "2001:db8::1".into();
    let walked = walk(&world, &create, |_, _| panic!("it asks for something"));
    is_over(&walked.reply, 3000, 300);
    world.ask(&ask(DESCRIBE, "2001:db8:0:1::1")).ok();
    world.ask(&ask(DESCRIBE, "192.0.2.1")).ok();
}

#[test]
fn a_crawl_of_all_repositories_is_apart() {
    let world = world();
    let export = Ask::get("com.atproto.sync.getRepo", "did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa");
    for left in ["5999", "5998", "5997"] {
        let reply = world.ask(&export);
        assert_eq!((header(&reply, "ratelimit-policy"), header(&reply, "ratelimit-remaining")), ("6000;w=300".into(), left.into()));
    }
    let reply = world.ask(&Ask::get(DESCRIBE, "")).ok();
    assert_eq!((header(&reply, "ratelimit-policy"), header(&reply, "ratelimit-remaining")), ("3000;w=300".into(), "2999".into()));
}

#[test]
fn the_nearest_limit_is_the_one_that_is_shown() {
    let world = world();
    for _ in 0..2990 {
        world.ask(&Ask::get(DESCRIBE, "")).ok();
    }
    let ask = sign_in("alice.pds.test", "192.0.2.1");
    let reply = go(&world, &ask);
    assert_eq!((header(&reply, "ratelimit-policy"), header(&reply, "ratelimit-remaining")), ("3000;w=300".into(), "9".into()));
    let all = (0..reply.headers.len()).map(|at| reply.headers.at(at));
    let exposed: Vec<String> = all
        .filter(|header| header.0.eq_ignore_ascii_case(b"access-control-expose-headers"))
        .map(|header| String::from_utf8_lossy(header.1).into_owned())
        .collect();
    assert!(exposed.join(", ").contains("RateLimit-Remaining"));
}

/// Each takes a hash, and an account can revoke one after the other.
#[test]
fn a_hundred_app_passwords_a_day() {
    let world = world();
    let session = go(&world, &Ask::post(CREATE, r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#)).ok().at("accessJwt");
    let app = |method: &str| Ask::post(&format!("com.atproto.server.{method}AppPassword"), r#"{"name":"phone"}"#).bearer(&session);
    for number in 1..=100 {
        let reply = go(&world, &app("create")).ok();
        assert_eq!(header(&reply, "ratelimit-remaining"), (100 - number).to_string());
        go(&world, &app("revoke")).ok();
    }
    is_over(&go(&world, &app("create")), 100, 24 * 60 * 60);
    go(&world, &app("revoke")).ok();
}

/// With this as the operator's password, if there is one.
fn as_operator(ask: &Ask, password: Option<&str>, ip: &str) -> Ask {
    let mut ask = ask.clone();
    ask.ip = ip.into();
    match password {
        Some(password) => ask.header("Authorization", &format!("Basic {}", encoding::base64_encode(format!("admin:{password}").as_bytes()))),
        None => ask,
    }
}

/// Each method that takes the operator's password, about somebody who isn't here.
fn of_operator() -> Vec<Ask> {
    let takes = |route: &&server::Route| matches!(route.auth, Auth::Admin | Auth::Moderator | Auth::AccessOrAdmin { .. });
    // The parameters come before the credentials, so they have to be right for all of them.
    let query = "did=did:plc:zzzzzzzzzzzzzzzzzzzzzzzz&dids=did:plc:zzzzzzzzzzzzzzzzzzzzzzzz&collection=a.b.c&rkey=x\
                 &cid=bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku&cids=bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku";
    let ask = |route: &server::Route| if route.verb == Verb::Post { Ask::post(route.nsid, "{}") } else { Ask::get(route.nsid, query) };
    server::ROUTES.iter().filter(takes).map(ask).collect()
}

/// They count together, or each of the methods that are open to the world would give ten more tries.
#[test]
fn ten_wrong_passwords_of_the_operator() {
    let all = of_operator();
    assert!(all.len() >= 12);
    for (first, ask) in all.iter().enumerate() {
        let world = world();
        let is_refused = |reply: &Reply| [401, 429].contains(&reply.status);
        for (count, next) in all.iter().cycle().skip(first).take(10).enumerate() {
            // The right one doesn't count.
            assert!(!is_refused(&go(&world, &as_operator(ask, Some("admin-pass"), "192.0.2.1"))), "{} after {count}", ask.nsid);
            let wrong = go(&world, &as_operator(next, Some(&format!("admin-pass{count}")), "192.0.2.1"));
            wrong.is(401, "AuthenticationRequired", "Authentication Required");
        }
        for password in ["admin-pass", "wrong", ""] {
            go(&world, &as_operator(ask, Some(password), "192.0.2.1")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        }
        // Whoever has no password goes on as ever, and so does the operator from somewhere else.
        assert_ne!(go(&world, &as_operator(ask, None, "192.0.2.1")).status, 429, "{}", ask.nsid);
        assert!(!is_refused(&go(&world, &as_operator(ask, Some("admin-pass"), "192.0.2.2"))), "{}", ask.nsid);
    }
}

#[test]
fn a_request_of_the_operator_goes_on() {
    let world = world();
    go(&world, &Ask::post(CREATE, r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#)).ok();
    let ask = Ask::post("com.atproto.server.createInviteCode", r#"{"useCount":1}"#);
    world.server.store.standin_cold(0);
    let walked = walk(&world, &as_operator(&ask, Some("admin-pass"), "192.0.2.1"), |_, _| {
        for _ in 0..11 {
            go(&world, &as_operator(&ask, Some("wrong"), "192.0.2.1"));
        }
        Act::Go
    });
    assert_eq!(walked.names(), ["cold"]);
    walked.reply.ok();
    go(&world, &as_operator(&ask, Some("admin-pass"), "192.0.2.1")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}

#[test]
fn nothing_is_counted_where_limits_are_off() {
    let world = World::new();
    let wrong = as_operator(&Ask::post("com.atproto.server.createInviteCode", "{}"), Some("wrong"), "192.0.2.1");
    assert!((0..20).all(|_| go(&world, &wrong).status == 401));
    for _ in 0..40 {
        let reply = go(&world, &sign_in("alice.pds.test", "192.0.2.1"));
        assert_eq!(reply.status, 401);
        assert_eq!(header(&reply, "ratelimit-limit"), "");
    }
}

/// How a request with this stranger's token ends, and how many documents were asked for.
fn asked(world: &World, stranger: &Stranger) -> (String, usize) {
    // The credentials are fine if it gets as far as this.
    let ask = Ask::poke("com.atproto.repo.uploadBlob").bearer(&stranger.token("com.atproto.repo.uploadBlob"));
    let walked = walk(world, &ask, |_, _| Act::Go);
    (walked.reply.at("message"), walked.names().len())
}

const WELCOME: &str = "A request body is expected but none was provided";
const WRONG: &str = "jwt signature does not match jwt issuer";

#[test]
fn wrong_tokens_of_one_did() {
    let world = World::new();
    let alice = Stranger::resident(&world, "alice");
    let impostor = Stranger { did: alice.did.clone(), key: Stranger::resident(&world, "eve").key };
    assert_eq!(asked(&world, &alice), (WELCOME.into(), 1));
    for number in 1..=15 {
        assert_eq!(asked(&world, &impostor), (WRONG.into(), if number <= 10 { 1 } else { 0 }), "{number}");
        // The document that we have still does for whom it is about.
        assert_eq!(asked(&world, &alice), (WELCOME.into(), 0));
    }
    // A new key isn't seen until the minute is over. Nobody else has to wait.
    let renewed = change_key(&world, &alice, Curve::P256, 9);
    assert_eq!(asked(&world, &renewed), ("could not verify jwt signature".into(), 0));
    let bob = Stranger::resident(&world, "bob");
    assert_eq!(asked(&world, &bob), (WELCOME.into(), 1));
    assert_eq!(asked(&world, &change_key(&world, &bob, Curve::P256, 9)), (WELCOME.into(), 1));
}

#[test]
fn wrong_tokens_of_many() {
    let world = World::new();
    let eve = Stranger::resident(&world, "eve");
    let mut questions = 0;
    let mut strangers = Vec::new();
    for number in 0..62 {
        let stranger = Stranger::resident(&world, &format!("stranger{number}"));
        // Somebody of whom we know nothing is asked for, whatever others did.
        assert_eq!(asked(&world, &stranger), (WELCOME.into(), 1));
        let impostor = Stranger { did: stranger.did.clone(), key: eve.key.clone() };
        for _ in 0..5 {
            let (message, count) = asked(&world, &impostor);
            assert_eq!(message, WRONG);
            questions += count;
        }
        strangers.push(stranger);
    }
    assert_eq!(questions, 300);
    for stranger in &strangers {
        assert_eq!(asked(&world, stranger), (WELCOME.into(), 0));
    }
}
