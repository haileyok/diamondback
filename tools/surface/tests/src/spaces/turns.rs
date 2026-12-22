//! Whose turn it is among the messages to other servers: 64 at once, 4 to one server, 16 of one account, and 16 places for those that have none.

use super::hosts::{host, setup};
use super::{Person, members, person};
use crate::world::{World, now_ms};
use server::courier::{Flight, Message, due};

/// An account that has written in so many spaces of others, whose hosts haven't heard of it.
fn busy(world: &World, name: &str, spaces: usize) -> Person {
    let who = person(world, name);
    let dora = host(world, &format!("host-of-{name}"));
    for at in 0..spaces {
        who.note(world, &format!("at:space/{}/com.example.forum/s{at}", dora.did), "a", "x");
    }
    who
}

fn number(world: &World, who: &Person) -> u32 {
    world.server.store.account(&who.did).unwrap()
}

/// What the courier would do with what is due now: each message with its place.
fn take_off(world: &World) -> Vec<(Message, Flight)> {
    let (messages, _) = due(&world.server, now_ms());
    messages.into_iter().filter_map(|message| Some((message.clone(), world.server.courier.take_off(&message)?))).collect()
}

fn of(all: &[(Message, Flight)], account: u32) -> usize {
    all.iter().filter(|one| one.0.account == account).count()
}

#[test]
fn one_account_has_sixteen() {
    let world = World::new();
    let (alice, bob) = (busy(&world, "alice", 100), busy(&world, "bob", 1));
    let (alice, bob) = (number(&world, &alice), number(&world, &bob));
    // Bob's is behind all of Alice's, and goes at once all the same.
    let mut flying = take_off(&world);
    assert_eq!((of(&flying, alice), of(&flying, bob)), (16, 1));
    assert_eq!(take_off(&world).len(), 0);
    // One place that is free is hers again.
    let (_, flight) = flying.remove(0);
    world.server.courier.land(flight, true);
    assert_eq!(take_off(&world).len(), 1);
}

/// Four accounts that are busy have three quarters of all places. Whoever has none under way still finds one.
#[test]
fn some_places_are_for_those_who_have_none() {
    let world = World::new();
    let loud: Vec<u32> = ["loud-1", "loud-2", "loud-3", "loud-4", "loud-5"].iter().map(|name| number(&world, &busy(&world, name, 20))).collect();
    let flying = take_off(&world);
    let counts: Vec<usize> = loud.iter().map(|account| of(&flying, *account)).collect();
    // The last two have one each of those that are kept.
    assert_eq!(counts, [16, 16, 16, 1, 1]);
    let quiet: Vec<u32> = (0..20).map(|at| number(&world, &busy(&world, &format!("quiet-{at}"), 2))).collect();
    let more = take_off(&world);
    assert!(more.len() == 14 && quiet.iter().all(|account| of(&more, *account) <= 1), "{}", more.len());
}

#[test]
fn one_server_has_four() {
    let world = World::new();
    busy(&world, "alice", 10);
    let courier = &world.server.courier;
    let mut flying = take_off(&world);
    let mut to_one = flying.split_off(4);
    assert!(flying.iter_mut().all(|(_, flight)| courier.turn_to(flight, "https://one.zz")));
    // Once more is the same place.
    assert!(courier.turn_to(&mut flying[0].1, "https://one.zz"));
    let (message, mut flight) = to_one.pop().unwrap();
    assert!(!courier.turn_to(&mut flight, "https://one.zz"));
    assert!(courier.turn_to(&mut to_one[0].1, "https://other.zz"));
    // It stands by, and isn't looked at again before there is a place.
    courier.stand_by(flight, "https://one.zz".into());
    assert_eq!(take_off(&world).len(), 0);
    courier.land(flying.pop().unwrap().1, true);
    let next = take_off(&world);
    assert!(next.iter().any(|one| one.0 == message));
}

/// Updates and messages that have a row share all of these.
#[test]
fn updates_count_with_the_others() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    for name in ["one", "two"] {
        world.net.lock().unwrap().syncers.push(format!("https://{name}.zz"));
        let holder = super::any_key(curve::Curve::P256).public().to_did_key();
        let body = format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"https://{name}.zz/a/path?x","token":"t"}}}}"#);
        world.ask(&crate::world::Ask::post(super::AUTHORIZE, &body)).ok();
    }
    let dora = host(&world, "dora");
    for at in 0..20 {
        alice.note(&world, &format!("at:space/{}/com.example.forum/s{at}", dora.did), "a", "x");
    }
    alice.note(&world, &space, "a", "x");
    let flying = take_off(&world);
    assert_eq!((flying.len(), world.server.courier.next_news().len()), (16, 0));
    for (_, flight) in flying.into_iter().take(1) {
        world.server.courier.land(flight, true);
    }
    let news = world.server.courier.next_news();
    // Only the server is left of what the syncer had said.
    assert!(news.len() == 1 && ["https://one.zz", "https://two.zz"].contains(&news[0].0.endpoint.as_str()));
}

/// 10,000 may wait, and no more than 1,000 of one authority. Those that are left out are the oldest.
#[test]
fn how_many_updates_wait() {
    let (world, alice, bob, _) = setup(&members(""));
    let news = |authority: u32, space: usize, text: &str| server::courier::News {
        authority,
        endpoint: format!("https://s{}.zz", space % 7),
        token: "t".into(),
        space: std::sync::Arc::new(format!("space {space}")),
        update: std::sync::Arc::new(json::Json::Text(text.into())),
    };
    let (alice, bob) = (number(&world, &alice), number(&world, &bob));
    let tell = |all: Vec<server::courier::News>| world.server.courier.tell(server::courier::After { news: all, wakes: false, ended: None });
    tell(vec![news(bob, 0, "his")]);
    tell((0..3000).map(|space| news(alice, space, "old")).collect());
    // The newest takes the place of the one before it.
    tell((2500..3000).map(|space| news(alice, space, "new")).collect());
    let (mut hers, mut his) = (Vec::new(), 0);
    loop {
        let flying = world.server.courier.next_news();
        if flying.is_empty() {
            break;
        }
        for (one, flight) in flying {
            if one.authority == bob { his += 1 } else { hers.push((one.space.to_string(), one.update.text().unwrap().to_string())) }
            world.server.courier.land(flight, true);
        }
    }
    assert_eq!((his, hers.len()), (1, 1000));
    let number = |space: &str| space.trim_start_matches("space ").parse::<usize>().unwrap();
    assert!(hers.iter().all(|one| number(&one.0) >= 1990 && (one.1 == "new") == (number(&one.0) >= 2500)));
}
