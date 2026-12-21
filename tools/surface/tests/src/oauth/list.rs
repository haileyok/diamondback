//! `/account`: somebody sees which apps may use their account, and ends what they don't want any more. What else can be done with it by whoever isn't
//! them. The passwords are hashed by `quick_hash`.

use super::methods::by;
use super::pages::{self, MAILED, NOT_IT, WRONG, account, fields, mailed, names, says, session, sign_in, tags};
use super::pushes::{self, APP, LOCAL, form, publish};
use super::tokens::{OLD_TOKEN, did_of, exchange, exchange_meanwhile, grants, is_refused, login_with, new_verifier, number_of, refresh, refresh_as, written_meanwhile};
use crate::accounts::sessions::app_password;
use crate::accounts::steps::{Act, Walk, change, put, quick_hash, row, rows, walk_job};
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, now_ms};
use encoding::{base64_encode, hex_encode};
use hash::{HmacKey, hmac_sha256, sha256};
use http::Method;
use oauth::Ticket;
use server::{Allowed, AppPassword, Grant, OAUTH, Pauses, Pending, Route, Spent, plain_time};

pub const PATH: &str = "/account";
pub const END: &str = "/account/end";
const HERE: &str = "https://pds.test";
const FORM: (&str, &str) = ("Content-Type", "application/x-www-form-urlencoded");
const MINUTE: u64 = 60 * 1000;
const DAY: u64 = 24 * 60 * MINUTE;
const TOO_OLD: &str = "This list is too old. Open the page again.";
const ENDED: &str = "That app has no access any more.";

/// With an app, Alice and Bob.
fn world() -> World {
    let world = pages::world();
    account(&world, "bob");
    world
}

fn route(path: &str, is_form: bool) -> &'static Route {
    let mut found = OAUTH.iter().filter(|route| route.nsid == path);
    let first = found.next().expect("no such page");
    if is_form { found.next().unwrap_or(first) } else { first }
}

fn filled(path: &str, pairs: &[(&str, &str)]) -> Ask {
    let mut ask = Ask::post(path, &form(pairs));
    ask.headers = vec![(FORM.0.into(), FORM.1.into()), ("Origin".into(), HERE.into())];
    ask
}

fn walk(world: &World, path: &str, ask: &Ask) -> Walk {
    walk_job(world, &mut ask.job_of(route(path, true)), |_, _| Act::Go)
}

/// The list, for whoever comes from this address with this password.
pub fn seen_from(world: &World, ip: &str, identifier: &str, password: &str, code: &str) -> Reply {
    let mut ask = filled(PATH, &[("identifier", identifier), ("password", password), ("code", code)]);
    ask.ip = ip.into();
    walk(world, PATH, &ask).reply
}

/// Ends the first app that is on this list, if there is one.
pub fn end_from(world: &World, ip: &str, page: &Reply) -> Option<Reply> {
    let (ends, ticket) = buttons(page);
    let mut ask = filled(END, &[("ticket", &ticket), ("grant", ends.first()?)]);
    ask.ip = ip.into();
    Some(walk(world, END, &ask).reply)
}

fn show(world: &World, identifier: &str, password: &str) -> Reply {
    walk(world, PATH, &filled(PATH, &[("identifier", identifier), ("password", password)])).reply
}

/// Alice's list.
fn list(world: &World) -> Reply {
    let shown = show(world, "alice.pds.test", "alice-pass");
    assert_eq!(shown.status, 200, "{}", shown.text());
    shown
}

fn press(world: &World, ticket: &str, grant: &str) -> Walk {
    walk(world, END, &filled(END, &[("ticket", ticket), ("grant", grant)]))
}

/// Presses the first button that goes with this app.
pub fn end_app(world: &World, page: &Reply, app: &str) -> Reply {
    let (ends, ticket) = buttons(page);
    let place = page.text().split("<section>").skip(1).position(|section| section.contains(&format!("<code>{}</code>", pages::escaped(app)))).expect("it isn't there");
    press(world, &ticket, &ends[place]).reply
}

/// The buttons on a list, in their order, and the ticket that goes with them.
fn buttons(page: &Reply) -> (Vec<String>, String) {
    let text = page.text();
    let tickets: Vec<String> = fields(page).into_iter().map(|(name, value)| (name == "ticket").then_some(value).unwrap()).collect();
    let ends: Vec<String> = tags(&text, "button").into_iter().map(|tag| (tag[0].1 == "grant").then(|| tag[1].1.clone()).unwrap()).collect();
    assert_eq!((tickets.len(), tags(&text, "form").len()), (ends.len(), ends.len()));
    assert!(tags(&text, "form").iter().all(|tag| *tag == [("method".to_string(), "post".to_string()), ("action".to_string(), END.to_string())]));
    assert!(tickets.iter().all(|ticket| *ticket == tickets[0]));
    (ends, tickets.first().cloned().unwrap_or_default())
}

/// What an app has that Alice, or somebody else, has let in.
fn begin(world: &World, client: &str, name: &str) -> Reply {
    exchange(world, &login_with(world, client, name, "atproto", &new_verifier())).ok()
}

fn ticket_of(account: u32, epoch: u64, made: u64) -> String {
    Ticket { account, epoch, made }.text(&key("oauth list"))
}

fn key(name: &str) -> HmacKey {
    HmacKey::new(&hmac_sha256(b"a secret of the tests", name.as_bytes()))
}

/// As a browser goes through it.
#[test]
fn somebody_ends_an_app() {
    let world = world();
    let (first, second) = (begin(&world, APP, "alice"), begin(&world, LOCAL, "alice"));
    let theirs = begin(&world, APP, "bob");
    // So that it's clear which was used last.
    let number = number_of(&world, "alice");
    let (key, mut grant) = grants(&world).into_iter().find(|(_, grant)| grant.client == APP).unwrap();
    (grant.created, grant.refreshed) = (now_ms() - 5 * DAY, now_ms() - 2 * DAY);
    put(&world, number, vec![(key.clone().into_bytes(), Some(grant.write()))]);

    let page = walk_job(&world, &mut Ask::get(PATH, "").job_of(route(PATH, false)), |_, _| Act::Go).reply;
    assert_eq!(page.status, 200);
    assert!(page.text().contains("<h1>Apps that can use your account at pds.test</h1>"));
    assert_eq!(tags(&page.text(), "form"), [[("method".into(), "post".into()), ("action".into(), PATH.into())]]);
    assert_eq!((names(&page), tags(&page.text(), "button")), (vec!["identifier".into(), "password".into()], vec![vec![]]));

    let page = list(&world);
    let text = page.text();
    assert!(text.contains("<h1>Apps that can use <strong>alice.pds.test</strong></h1>"), "{text}");
    let day = |ms: u64| plain_time(ms)[..10].to_string();
    let theirs_is = format!(
        "<section><h2>app.zz</h2><p><code>https://app.zz/client.json</code></p><p>Allowed on {}, and last renewed on {}. Its access ends on {}.</p>\
         <details><summary>What it can do</summary><ul><li>",
        day(grant.created),
        day(grant.refreshed),
        day(grant.created + 14 * DAY)
    );
    assert!(text.contains(&theirs_is), "{text}");
    let local = format!("<section><h2>A program on a computer</h2><p><code>{}</code></p>", pages::escaped(LOCAL));
    // The one that was used last is the first.
    assert!(text.find(&local).unwrap() < text.find(&theirs_is).unwrap(), "{text}");
    let (ends, ticket) = buttons(&page);
    assert_eq!((ends.len(), format!("o/g/{}", ends[1])), (2, key.clone()));

    let events = world.events().len();
    let after = press(&world, &ticket, &ends[1]);
    assert_eq!((after.names(), after.reply.status), (vec![], 200));
    says(&after.reply, 200, ENDED);
    assert_eq!(buttons(&after.reply), (vec![ends[0].clone()], ticket.clone()));
    assert!(!after.reply.text().contains("app.zz"));
    // It is over at once, and nothing else is.
    let whoami = Ask::get("com.atproto.server.getSession", "");
    world.ask(&by(&world, &whoami, &first.at("access_token"))).is(401, "invalid_token", "Invalid token");
    is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
    world.ask(&by(&world, &whoami, &second.at("access_token"))).ok();
    refresh_as(&world, LOCAL, &second.at("refresh_token")).ok();
    refresh(&world, &theirs.at("refresh_token")).ok();
    assert_eq!((grants(&world).len(), world.events().len()), (1, events));
    // Whoever presses twice gets the second answer.
    let again = press(&world, &ticket, &ends[1]).reply;
    says(&again, 200, ENDED);
    assert_eq!(buttons(&again).0, [ends[0].clone()]);
    let last = press(&world, &ticket, &ends[0]).reply;
    says(&last, 200, "There are none.");
    assert_eq!((buttons(&last).0.len(), grants(&world)), (0, vec![]));
    says(&list(&world), 200, "There are none.");
}

/// Alice has let the app in, and it hasn't come for its tokens. She can end that just as well, and has the word of the page that it's over.
#[test]
fn an_app_that_has_not_come_yet() {
    // If it's the only one there is one.
    let other = world();
    login_with(&other, APP, "alice", "atproto", &new_verifier());
    assert!(!list(&other).text().contains("There are none."));

    let world = world();
    begin(&world, LOCAL, "alice");
    let verifier = new_verifier();
    let login = login_with(&world, APP, "alice", "atproto transition:generic", &verifier);
    let page = list(&world);
    let text = page.text();
    let first = "</h1><section><h2>app.zz</h2><p><code>https://app.zz/client.json</code></p><p>Allowed within the last 5 minutes. It hasn't used that yet, but still can.</p>\
        <details><summary>What it can do</summary><ul><li";
    assert!(text.contains(first) && text.matches("<section>").count() == 2 && text.contains("anything that you publish"), "{text}");
    let (ends, ticket) = buttons(&page);
    assert_eq!(ends[0], login.code[4..36]);

    let after = press(&world, &ticket, &ends[0]);
    assert_eq!((after.names(), after.reply.status), (vec![], 200));
    says(&after.reply, 200, ENDED);
    assert_eq!(buttons(&after.reply).0, [ends[1].clone()]);
    is_refused(&exchange(&world, &login), "Invalid code");
    // Neither the code nor its challenge is ever good again, as if it had been used. And the other app goes on.
    says(&press(&world, &ticket, &ends[0]).reply, 200, ENDED);
    is_refused(&exchange(&world, &login_with(&world, APP, "alice", "atproto", &verifier)), "Code challenge already used");
    assert_eq!(grants(&world).iter().map(|(_, grant)| grant.client.as_str()).collect::<Vec<_>>(), [LOCAL]);
}

/// It comes while the list is on the screen, or at the very moment when somebody presses the button. What it got ends.
#[test]
fn an_app_that_comes_meanwhile() {
    for is_at_once in [false, true] {
        let world = world();
        let login = login_with(&world, APP, "alice", "atproto", &new_verifier());
        let (ends, ticket) = buttons(&list(&world));
        match is_at_once {
            true => exchange_meanwhile(&world, &login),
            false => drop(exchange(&world, &login).ok()),
        }
        says(&press(&world, &ticket, &ends[0]).reply, 200, ENDED);
        // As if the app had come and gone.
        assert!(grants(&world).is_empty() && Spent::read(&row(&world, 0, format!("o/q/{}", ends[0]).as_bytes()).unwrap()).unwrap().grant != [0; 8]);
        is_refused(&exchange(&world, &login), "Invalid code");
        says(&list(&world), 200, "There are none.");
    }
}

/// What the account notes of an app that may come is gone once it has come, and once somebody turned it away.
#[test]
fn an_app_is_noted_until_it_comes() {
    let world = world();
    let number = number_of(&world, "alice");
    let noted = || rows(&world, number, "o/w/").len();
    for has_come in [true, false] {
        let login = login_with(&world, APP, "alice", "atproto", &new_verifier());
        let (ends, ticket) = buttons(&list(&world));
        assert_eq!((noted(), &ends[0]), (1, &login.code[4..36].to_string()));
        if has_come {
            exchange(&world, &login).ok();
        } else {
            says(&press(&world, &ticket, &ends[0]).reply, 200, ENDED);
        }
        assert_eq!(noted(), 0, "{has_come}");
    }
}

/// Who may come is there for as long as they may, whatever else is in the rows. One that didn't come goes with the next that is let in.
#[test]
fn who_may_still_come() {
    let world = world();
    let number = number_of(&world, "alice");
    let login = login_with(&world, APP, "alice", "atproto", &new_verifier());
    let id = login.code[4..36].to_string();
    let asked = format!("o/q/{id}").into_bytes();
    let whole = Allowed::read(&row(&world, 0, &asked).unwrap()).unwrap();
    let count = || buttons(&list(&world)).0.len();
    for (at, account, epoch, shown) in [
        (whole.at, whole.account, whole.epoch, 1),
        (whole.at - 5 * MINUTE + 5000, whole.account, whole.epoch, 1),
        (whole.at - 5 * MINUTE, whole.account, whole.epoch, 0),
        (whole.at, whole.account + 1, whole.epoch, 0),
        (whole.at, whole.account, whole.epoch + 1, 0),
    ] {
        put(&world, 0, vec![(asked.clone(), Some(Allowed { at, account, epoch, ..whole.clone() }.write()))]);
        put(&world, number, vec![(format!("o/w/{id}").into_bytes(), Some(Pending { client: APP.into() }.write()))]);
        assert_eq!(count(), shown, "{at} {account} {epoch}");
        // Whatever isn't there can't be ended by its number either.
        let before = row(&world, 0, &asked);
        says(&press(&world, &ticket_of(number, 0, now_ms()), &id).reply, 200, ENDED);
        assert_eq!(row(&world, 0, &asked) == before, shown == 0, "{at} {account} {epoch}");
    }

    // A request can be allowed for half an hour, and the app come for 5 minutes after that.
    let old = |minutes: u64| format!("o/w/{:012x}{}", now_ms() - minutes * MINUTE, "0".repeat(20)).into_bytes();
    let (gone, kept) = (old(35), old(34));
    put(&world, number, [&gone, &kept].map(|key| (key.clone(), Some(Pending { client: APP.into() }.write()))).into());
    login_with(&world, LOCAL, "alice", "atproto", &new_verifier());
    assert_eq!((row(&world, number, &gone).is_none(), row(&world, number, &kept).is_some(), count()), (true, true, 1));
}

/// Bob's request is no secret, as it stands in the address of our page. With it Alice ends nothing of his, whether his app has come or not.
#[test]
fn what_somebody_else_has_allowed() {
    let world = world();
    let ticket = ticket_of(number_of(&world, "alice"), 0, now_ms());
    let login = login_with(&world, APP, "bob", "atproto", &new_verifier());
    let press = || says(&press(&world, &ticket, &login.code[4..36]).reply, 200, ENDED);
    press();
    let given = exchange(&world, &login).ok();
    press();
    refresh(&world, &given.at("refresh_token")).ok();
}

/// A button that ends nothing has the whole list read again, from whatever address it comes, and a ticket is good for many of them.
#[test]
fn how_often_a_button_ends_nothing() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    publish(&world, LOCAL);
    account(&world, "alice");
    let mut address = 0;
    let number = number_of(&world, "alice");
    let mut press = |epoch: u64, name: &str| {
        address += 1;
        let mut ask = filled(END, &[("ticket", &ticket_of(number, epoch, now_ms())), ("grant", name)]);
        ask.ip = format!("203.0.{}.{}", address / 250, address % 250);
        walk(&world, END, &ask).reply
    };
    let login = login_with(&world, APP, "alice", "atproto", &new_verifier());
    begin(&world, APP, "alice");
    let id = grants(&world)[0].0.replace("o/g/", "");
    for count in 0..200 {
        let name = if count % 2 == 0 { "1f".repeat(8) } else { "1f".repeat(16) };
        says(&press(0, &name), 200, ENDED);
    }
    says(&press(0, &"1f".repeat(8)), 429, "Wait a few minutes. Then open the page again.");
    // One that ends something always goes.
    says(&press(0, &id), 200, ENDED);
    says(&press(0, &login.code[4..36]), 200, "There are none.");
    says(&press(0, &id), 429, "Wait a few minutes. Then open the page again.");
    // Whoever had the last password hasn't used up what the new one may.
    change(&world, &did_of(&world, "alice"), |account| account.epoch += 1);
    says(&press(1, &id), 200, ENDED);
}

/// Two that sign, one of which has ended by its age, one that a new password ended, and one that is too old.
#[test]
fn only_what_is_good_is_there() {
    let world = world();
    let number = number_of(&world, "alice");
    let now = now_ms();
    let grant = |name: &str, signer: bool, created: u64, refreshed: u64, epoch: u64| {
        let grant = Grant {
            did: did_of(&world, "alice"),
            client: format!("https://{name}.zz/x.json"),
            key: "k".into(),
            signer: signer.then(|| "s".to_string()),
            scope: "atproto".into(),
            asked: None,
            created: now - created,
            refreshed: now - refreshed,
            count: 1,
            part: [0; 8],
            ends: now,
            epoch,
        };
        let mut id = [0; 8];
        id.copy_from_slice(&sha256(name.as_bytes())[..8]);
        (format!("o/g/{}", hex_encode(&id)).into_bytes(), Some(grant.write()))
    };
    let year = 365 * DAY + DAY / 4;
    put(
        &world,
        number,
        vec![
            grant("old", false, 14 * DAY, MINUTE, 0),
            grant("signs", true, 100 * DAY, 10 * DAY, 0),
            grant("unused", true, 100 * DAY, year / 4, 0),
            grant("ancient", true, 2 * year, MINUTE, 0),
            grant("other", false, DAY, MINUTE, 7),
        ],
    );
    let page = list(&world).text();
    assert_eq!(page.matches("<section>").count(), 1, "{page}");
    let ends = plain_time(now - 10 * DAY + year / 4)[..10].to_string();
    assert!(page.contains("<h2>signs.zz</h2>") && page.contains(&format!("Unless it is renewed again, its access ends on {ends}.</p>")), "{page}");
}

/// The list is for whoever has the account's own password, and says no more than the other page to anybody else.
#[test]
fn who_cannot_see_the_list() {
    let world = world();
    begin(&world, APP, "alice");
    let did = did_of(&world, "alice");
    let down = account(&world, "down");
    change(&world, &down, |account| account.takedown = Some("x".into()));
    let mut seen = Vec::new();
    for identifier in ["alice.pds.test", "nobody.pds.test", "nobody@example.com", "not a name", "", "down.pds.test"] {
        let walked = walk(&world, PATH, &filled(PATH, &[("identifier", identifier), ("password", "nope")]));
        says(&walked.reply, 400, WRONG);
        seen.push((walked.reply.text().replace(&format!("value=\"{identifier}\"></label>"), "value=\"\"></label>"), walked.names()));
    }
    assert_eq!(seen[0].1, ["check"]);
    assert!(seen.iter().all(|one| *one == seen[0]));
    says(&show(&world, "down.pds.test", "down-pass"), 400, "This account has been taken down");
    app_password(&world, &did, "phone", "abcd-efgh-ijkl-mnop", true);
    session(&world, &sign_in("alice.pds.test", "abcd-efgh-ijkl-mnop", "")).ok();
    let refused = show(&world, "alice.pds.test", "abcd-efgh-ijkl-mnop");
    says(&refused, 400, "App passwords don't work here. Use the password of your account.");
    assert!(!refused.text().contains("app.zz"));
    // By their DID or address too, and however they write it.
    for identifier in [did.as_str(), "alice@example.com", " @Alice.pds.test "] {
        assert!(show(&world, identifier, "alice-pass").text().contains("app.zz"), "{identifier}");
    }
}

/// An account that wants a code from a mail wants it here too, and one mail lets somebody in once.
#[test]
fn the_list_wants_the_code_too() {
    let world = world();
    begin(&world, APP, "alice");
    let did = did_of(&world, "alice");
    change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let with = |code: &str| walk(&world, PATH, &filled(PATH, &[("identifier", "alice.pds.test"), ("password", "alice-pass"), ("code", code)])).reply;
    let asks = show(&world, "alice.pds.test", "alice-pass");
    says(&asks, 200, MAILED);
    assert_eq!((names(&asks), asks.text().contains("app.zz")), (vec!["identifier".into(), "password".into(), "code".into()], false));
    let wrong = with("AAAAA-AAAAA");
    says(&wrong, 400, NOT_IT);
    assert_eq!(names(&wrong).len(), 3);
    let code = mailed(&world);
    assert!(with(&code).text().contains("app.zz"));
    assert!(!with(&code).text().contains("app.zz"));
}

/// Guesses count together with those at the other doors. And nobody needs to end this many.
#[test]
fn how_often_somebody_may_try() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    account(&world, "alice");
    for number in 0..30 {
        if number % 2 == 0 {
            session(&world, &sign_in("alice.pds.test", "nope", "")).is(401, "AuthenticationRequired", WRONG);
        } else {
            says(&show(&world, "alice.pds.test", "nope"), 400, WRONG);
        }
    }
    says(&show(&world, "alice.pds.test", "alice-pass"), 429, "Wait a few minutes. Then open the page again.");
    session(&world, &sign_in("alice.pds.test", "alice-pass", "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    for _ in 0..300 {
        says(&press(&world, "x", "y").reply, 400, TOO_OLD);
    }
    says(&press(&world, "x", "y").reply, 429, "Wait a few minutes. Then open the page again.");
}

/// What the page has beside each button, in place of the password.
#[test]
fn what_a_ticket_is_good_for() {
    let world = world();
    begin(&world, APP, "alice");
    begin(&world, APP, "bob");
    let (alice, bob) = (number_of(&world, "alice"), number_of(&world, "bob"));
    let (ends, ticket) = buttons(&list(&world));
    let now = now_ms();
    let is_whole = |ticket: &str| Ticket::read(ticket, &key("oauth list"), 10 * MINUTE, now_ms()).is_some();
    assert!(is_whole(&ticket) && ticket.starts_with("own-") && ticket.len() == 4 + 72);
    // Somebody else's list opens nobody's, whatever they put into the button.
    says(&press(&world, &ticket_of(bob, 0, now), &ends[0]).reply, 200, ENDED);
    assert_eq!(grants(&world).len(), 1);
    // Any letter of it that is another one
    for at in 0..ticket.len() {
        let mut other = ticket.clone().into_bytes();
        other[at] = if other[at] == b'0' { b'1' } else { b'0' };
        says(&press(&world, &String::from_utf8(other).unwrap(), &ends[0]).reply, 400, TOO_OLD);
    }
    let bare = |bytes: &[u8]| format!("own-{}{}", hex_encode(bytes), hex_encode(&key("oauth list").mac(bytes)[..16]));
    for wrong in [
        String::new(),
        "own-".into(),
        ticket[4..].to_string(),
        format!("{ticket}00"),
        ticket[..ticket.len() - 2].to_string(),
        bare(&[0; 16]),
        bare(&[0; 21]),
        // By another of our keys
        Ticket { account: alice, epoch: 0, made: now }.text(&key("oauth code")),
        Ticket { account: alice, epoch: 0, made: now }.text(&key("oauth refresh")),
        // What another kind of token begins with
        ticket.replace("own-", "ref-"),
        ticket_of(alice, 0, now - 10 * MINUTE),
        // An account that isn't there, and one that had another password
        ticket_of(99, 0, now),
        ticket_of(alice, 1, now),
    ] {
        says(&press(&world, &wrong, &ends[0]).reply, 400, TOO_OLD);
    }
    // Ten minutes, and not one moment more
    let lasts = |after: u64| Ticket::read(&ticket_of(alice, 0, 1000), &key("oauth list"), 10 * MINUTE, 1000 + after).is_some();
    assert_eq!([0, 10 * MINUTE - 1, 10 * MINUTE].map(lasts), [true, true, false]);
    for wrong in ["", "1f", "x", &format!("{}00", ends[0]), "../../../../../."] {
        says(&press(&world, &ticket, wrong).reply, 400, "This isn't an answer that our page gives. Open the page again.");
    }
    assert_eq!(grants(&world).len(), 1);
    says(&press(&world, &ticket_of(alice, 0, now - 9 * MINUTE), &ends[0]).reply, 200, ENDED);
    assert_eq!(grants(&world), []);
    // And it's nothing for any other door.
    world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&ticket)).is(400, "InvalidToken", "Token could not be verified");
}

/// Whoever had the list open can do nothing any more once the account has another password.
#[test]
fn a_new_password_ends_the_ticket() {
    let world = world();
    begin(&world, APP, "alice");
    let (ends, ticket) = buttons(&list(&world));
    let did = did_of(&world, "alice");
    change(&world, &did, |account| account.epoch += 1);
    let refused = press(&world, &ticket, &ends[0]).reply;
    says(&refused, 400, TOO_OLD);
    assert!(!refused.text().contains("app.zz") && !refused.text().contains("alice"));
    // Whoever gives the new one has the list again, and its buttons are good.
    begin(&world, APP, "alice");
    let (ends, ticket) = buttons(&list(&world));
    assert_eq!(ends.len(), 1);
    says(&press(&world, &ticket, &ends[0]).reply, 200, ENDED);
}

/// A program at `http://localhost` calls itself what it likes.
#[test]
fn an_apps_name_is_a_text() {
    const NAME: &str = "http://localhost?scope=atproto&x=<b title=\"'\">";
    let world = world();
    begin(&world, LOCAL, "alice");
    let (key, mut grant) = grants(&world).remove(0);
    grant.client = NAME.into();
    put(&world, number_of(&world, "alice"), vec![(key.into_bytes(), Some(grant.write()))]);
    let text = list(&world).text();
    assert!(text.contains(&format!("<h2>A program on a computer</h2><p><code>{}</code></p>", pages::escaped(NAME))) && !text.contains("<b "), "{text}");
}

/// The app comes for new tokens at the same moment. It's over all the same.
#[test]
fn an_app_that_goes_on_meanwhile() {
    let world = world();
    begin(&world, APP, "alice");
    let (ends, ticket) = buttons(&list(&world));
    let (key, mut grant) = grants(&world).remove(0);
    grant.count += 1;
    let number = number_of(&world, "alice");
    written_meanwhile(&world, number, key.clone().into_bytes(), Some(grant.write()));
    says(&press(&world, &ticket, &ends[0]).reply, 200, ENDED);
    assert!(row(&world, number, key.as_bytes()).is_none());
}

/// Another site can neither open the list in somebody's name, nor end an app, nor show the page inside its own.
#[test]
fn a_list_from_elsewhere() {
    let world = world();
    begin(&world, APP, "alice");
    let (ends, ticket) = buttons(&list(&world));
    let forms = [(PATH, vec![("identifier", "alice.pds.test"), ("password", "alice-pass")]), (END, vec![("ticket", ticket.as_str()), ("grant", ends[0].as_str())])];
    for (path, pairs) in &forms {
        let from = |headers: &[(&str, &str)]| {
            let mut ask = filled(path, pairs);
            ask.headers.truncate(1);
            for (name, value) in headers {
                ask = ask.header(name, value);
            }
            walk(&world, path, &ask)
        };
        for headers in [&[("Origin", "https://evil.zz")][..], &[("Origin", "null")], &[], &[("Sec-Fetch-Site", "same-site")], &[("Origin", "https://alice.pds.test")]] {
            let walked = from(headers);
            assert!(walked.stops.is_empty(), "{headers:?}");
            says(&walked.reply, 403, "This form came from another page. Open the page again.");
        }
        for place in ["iframe", "empty", ""] {
            says(&from(&[("Origin", HERE), ("Sec-Fetch-Dest", place)]).reply, 403, "This page can't be part of another one.");
            let mut opened = Ask::get(PATH, "").header("Sec-Fetch-Dest", place).job_of(route(PATH, false));
            says(&walk_job(&world, &mut opened, |_, _| Act::Go).reply, 403, "This page can't be part of another one.");
        }
    }
    assert_eq!(grants(&world).len(), 1);
}

/// The same headers as the other page, and nothing in it that a browser would run or fetch. With real hashes and through the driver, which lets no answer to a
/// password go out before its time.
#[test]
fn the_lists_headers() {
    let world = pushes::world();
    publish(&world, APP);
    let number = world.server.store.account(&world.account("alice").at("did")).unwrap();
    let grant = Grant {
        did: "did:web:a.zz".into(),
        client: APP.into(),
        key: "k".into(),
        signer: None,
        scope: "atproto".into(),
        asked: None,
        created: now_ms(),
        refreshed: now_ms(),
        count: 1,
        part: [0; 8],
        ends: now_ms(),
        epoch: 0,
    };
    let (ends, ticket) = (["1f".repeat(8)], ticket_of(number, 0, now_ms()));
    put(&world, number, vec![(format!("o/g/{}", ends[0]).into_bytes(), Some(grant.write()))]);
    let site = Site::of(world);
    let begun = std::time::Instant::now();
    let ours = |path: &'static str, body: &[u8]| site.answer(&Sent::post(path, body).header("Origin", HERE).header(FORM.0, FORM.1).header("Accept-Encoding", "gzip"));
    let right = form(&[("identifier", "alice.pds.test"), ("password", "alice-pass")]);
    let wrong = form(&[("identifier", "alice.pds.test"), ("password", "nope")]);
    let end = form(&[("ticket", &ticket), ("grant", &ends[0])]);
    for (answer, status) in [
        (site.answer(&Sent::get(PATH)), 200),
        (site.answer(&Sent::new(Method::Head, PATH)), 200),
        (site.answer(&Sent::get(PATH).header("Sec-Fetch-Dest", "iframe")), 403),
        (site.answer(&Sent::post(PATH, right.as_bytes())), 403),
        (ours(PATH, wrong.as_bytes()), 400),
        (ours(PATH, right.as_bytes()), 200),
        (ours(PATH, b"identifier=a&identifier=b"), 400),
        (ours(END, end.as_bytes()), 200),
        (ours(END, b""), 400),
    ] {
        assert_eq!(answer.status, status, "{}", answer.text());
        let get = |name: &str| answer.headers.get(name).unwrap_or("-");
        for (name, value) in [
            ("cache-control", "no-store, no-transform"),
            ("x-frame-options", "DENY"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "same-origin"),
            ("cross-origin-opener-policy", "same-origin"),
            ("access-control-allow-origin", "-"),
            ("set-cookie", "-"),
            ("content-encoding", "-"),
            ("content-type", "text/html; charset=utf-8"),
        ] {
            assert_eq!(get(name), value, "{name} of {status}");
        }
        let page = answer.text();
        let style = page.split_once("<style>").unwrap().1.split_once("</style>").unwrap().0;
        assert!(get("content-security-policy").contains(&format!("'sha256-{}='", base64_encode(&sha256(style.as_bytes())))));
        for loud in ["<script", "<a", "<img", "<link", "<iframe", "src=", "href=", "style=", "url("] {
            assert!(!page.contains(loud), "{loud} in {page}");
        }
    }
    assert!(begun.elapsed().as_millis() >= 700);
    let mut verbs = site.answer(&Sent::new(Method::Put, PATH));
    assert_eq!((verbs.status, verbs.headers.get("allow")), (405, Some("OPTIONS, GET, HEAD, POST")));
    verbs = site.answer(&Sent::get(END));
    assert_eq!((verbs.status, verbs.headers.get("allow")), (405, Some("OPTIONS, POST")));
    let off = Site::of(World::new());
    for sent in [Sent::get(PATH), Sent::post(PATH, b""), Sent::post(END, b"")] {
        assert_eq!(off.answer(&sent).status, 404);
    }
}

/// As many apps as an account can have, and each may do as much as one can: the page has all the buttons, and doesn't grow without end.
#[test]
fn a_very_long_list() {
    let world = world();
    let number = number_of(&world, "alice");
    let methods: Vec<String> = (0..980).map(|one| format!("rpc:com.example.method{one:04}?aud=*")).collect();
    let scope = format!("atproto {}", methods.join(" "));
    assert!(scope.len() > 31_000 && scope.len() < 32 * 1024);
    let now = now_ms();
    let grant = |one: u64| Grant {
        did: did_of(&world, "alice"),
        client: format!("https://a{one}.zz/x.json"),
        key: "k".into(),
        signer: None,
        scope: scope.clone(),
        asked: None,
        created: now,
        refreshed: now + one,
        count: 1,
        part: [0; 8],
        ends: now,
        epoch: 0,
    };
    put(&world, number, (0..200).map(|one| (format!("o/g/{one:016x}").into_bytes(), Some(grant(one).write()))).collect());
    let page = list(&world);
    let text = page.text();
    assert_eq!((buttons(&page).0.len(), text.matches("<summary>").count(), text.matches("What it can do is too much to show here.").count()), (200, 4, 196));
    assert!(text.len() < 400_000, "{}", text.len());
    // Those that were used last are shown whole.
    assert!(text.find("a199.zz").unwrap() < text.find("a0.zz").unwrap());
}
