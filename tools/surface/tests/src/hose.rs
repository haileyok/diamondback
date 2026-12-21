//! The firehose's consumers, driven as http drives them.

use crate::sync::Owner;
use crate::world::{Ask, World, client, now_ms};
use cbor::Value;
use http::{Next, Source, Waker};
use server::{Consumer, Hose};
use std::sync::Arc;
use store::{Batch, Event, Position, Reads};

/// Somebody who listens.
struct Listener {
    consumer: Consumer,
    waker: Waker,
}

#[derive(Debug, PartialEq)]
enum Heard {
    /// The kind of a message, and its `seq`.
    Event(String, u64),
    Info(String, String),
    Error(String, String),
    /// Nothing for now.
    Wait,
    /// The close frame.
    Closed(u16, String),
}

fn text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::Text(text)) => text.clone(),
        _ => panic!("no {key}"),
    }
}

fn hear(bytes: &[u8]) -> Heard {
    let Ok((header, length)) = cbor::decode_prefix(bytes, &cbor::Limits::RECORD) else { panic!("no header") };
    let Ok(body) = cbor::decode(&bytes[length..], &cbor::Limits::RECORD) else { panic!("no body") };
    if matches!(header.get("op"), Some(Value::Int(-1))) {
        assert!(header.get("t").is_none());
        return Heard::Error(text(&body, "error"), text(&body, "message"));
    }
    assert!(matches!(header.get("op"), Some(Value::Int(1))));
    let kind = text(&header, "t");
    match body.get("seq") {
        Some(Value::Int(seq)) => Heard::Event(kind, *seq as u64),
        None => {
            assert_eq!(kind, "#info");
            Heard::Info(text(&body, "name"), text(&body, "message"))
        }
        _ => panic!("a strange seq"),
    }
}

impl Listener {
    fn new(hose: &Hose, query: &str) -> Listener {
        let ask = Ask::get("com.atproto.sync.subscribeRepos", query);
        let mut consumer = hose.consumer(&ask.query);
        let waker = Waker::standin();
        consumer.start(waker.clone());
        Listener { consumer, waker }
    }

    fn next(&mut self) -> Heard {
        match self.consumer.next(1) {
            Next::Data(bytes) => hear(&bytes),
            Next::Wait => Heard::Wait,
            Next::End => {
                let (code, reason) = self.consumer.close();
                Heard::Closed(code, reason)
            }
            Next::Fail => panic!("it broke off"),
        }
    }

    /// All that it hears until it has to wait, or until the end.
    fn all(&mut self) -> Vec<Heard> {
        let mut all = Vec::new();
        loop {
            match self.next() {
                Heard::Wait => return all,
                last @ Heard::Closed(..) => {
                    all.push(last);
                    return all;
                }
                heard => all.push(heard),
            }
        }
    }

    fn seqs(&mut self) -> Vec<u64> {
        self.all()
            .into_iter()
            .map(|heard| match heard {
                Heard::Event(_, seq) => seq,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// The next events, for which it may have to wait.
    fn seqs_from_disk(&mut self, count: usize) -> Vec<u64> {
        let mut seqs = Vec::new();
        while seqs.len() < count {
            match self.next() {
                Heard::Event(_, seq) => seqs.push(seq),
                Heard::Wait => assert!(self.waker.standin_wait(5000), "nobody woke it after {seqs:?}"),
                other => panic!("{other:?}"),
            }
        }
        seqs
    }

    fn is_woken(&self) -> bool {
        self.waker.standin_wait(0)
    }
}

pub fn batch() -> Batch {
    Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] }
}

/// An event with nothing in it but its number and some bytes.
fn event(account: u32, size: usize) -> Event {
    let mut bytes = b"\xa2at\x65#testbop\x01\xa2cpad".to_vec();
    cbor::encode(&Value::Bytes(vec![7; size]), &mut bytes);
    bytes.extend_from_slice(b"cseq\x1b");
    let seq_at = bytes.len();
    bytes.extend_from_slice(&(1u64 << 32).to_be_bytes());
    Event { account, bytes, seq_at, time_ms: now_ms() }
}

fn emit(world: &World, count: usize) {
    let mut batch = batch();
    batch.events.extend((0..count).map(|_| event(0, 100)));
    world.server.store.submit(batch).unwrap();
}

fn positions(world: &World) -> Vec<u64> {
    let events = world.server.store.events_after(Position(0), usize::MAX, Reads::Wait).unwrap().events;
    events.iter().map(|event| event.0.0).collect()
}

fn hose(world: &World) -> Hose {
    Hose::start(world.server.clone())
}

/// What somebody hears in front of whose next event some were lost.
fn some_lost() -> Heard {
    Heard::Info("OutdatedCursor".into(), "Some events can't be read any more. Possibly missing events".into())
}

fn outdated() -> Heard {
    Heard::Info("OutdatedCursor".into(), "Requested cursor exceeded limit. Possibly missing events".into())
}

#[test]
fn from_the_beginning_it_hears_all_events_as_they_are_stored() {
    let world = World::new();
    let hose = hose(&world);
    world.account("alice");
    let mut listener = Listener::new(&hose, "cursor=0");
    let stored = world.server.store.events_after(Position(0), usize::MAX, Reads::Wait).unwrap().events;
    assert_eq!(stored.len(), 4);
    for (_, bytes) in &stored {
        match listener.consumer.next(1 << 16) {
            // Not a copy of it
            Next::Data(got) => assert!(Arc::ptr_eq(&got, bytes)),
            _ => panic!("it ended"),
        }
    }
    assert_eq!(listener.next(), Heard::Wait);
}

#[test]
fn it_goes_on_after_its_cursor() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 300);
    let all = positions(&world);
    for from in [0, 1, 150, 298, 299] {
        let mut listener = Listener::new(&hose, &format!("cursor={}", all[from]));
        assert_eq!(listener.seqs(), all[from + 1..]);
        assert_eq!(listener.next(), Heard::Wait);
    }
}

#[test]
fn without_a_cursor_it_hears_what_comes_after_it_connects() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 3);
    for query in ["", "cursor=", "bogus=1"] {
        let before = positions(&world).len();
        let ask = Ask::get("com.atproto.sync.subscribeRepos", query);
        let mut consumer = hose.consumer(&ask.query);
        // These come before http asks for the first time.
        emit(&world, 2);
        let waker = Waker::standin();
        consumer.start(waker.clone());
        let mut listener = Listener { consumer, waker };
        assert_eq!(listener.seqs(), positions(&world)[before..]);
    }
}

#[test]
fn one_that_waits_is_woken_once_for_a_group() {
    let world = World::new();
    let hose = hose(&world);
    let mut listeners: Vec<Listener> = (0..5).map(|_| Listener::new(&hose, "")).collect();
    for round in 1..=3 {
        for listener in &mut listeners {
            assert_eq!(listener.next(), Heard::Wait);
            assert!(!listener.is_woken());
        }
        emit(&world, round);
        let all = positions(&world);
        for listener in &mut listeners {
            assert!(listener.is_woken());
            assert!(!listener.is_woken());
            assert_eq!(listener.seqs(), all[all.len() - round..]);
        }
    }
    // Who was woken and hasn't come yet isn't woken for every group in between.
    assert_eq!(listeners[0].next(), Heard::Wait);
    emit(&world, 1);
    assert!(listeners[0].is_woken());
    emit(&world, 1);
    assert!(!listeners[0].is_woken());
    assert_eq!(listeners[0].seqs().len(), 2);
    // Those who aren't at the end aren't bothered either.
    let mut busy = Listener::new(&hose, "cursor=0");
    assert!(matches!(busy.next(), Heard::Event(..)));
    emit(&world, 1);
    assert!(!busy.is_woken());
}

/// Two threads: one stores, and one listens the way http does, which asks again only once it was woken.
#[test]
fn no_wake_is_lost() {
    let world = World::new();
    let hose = hose(&world);
    let count = 20_000;
    let mut listener = Listener::new(&hose, "");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for i in 0..count {
                emit(&world, 1);
                if i % 7 == 0 {
                    std::thread::yield_now();
                }
            }
        });
        let mut last = 0;
        let mut heard = 0;
        while heard < count {
            match listener.next() {
                Heard::Event(_, seq) => {
                    assert!(last == 0 || seq == last + 1);
                    last = seq;
                    heard += 1;
                }
                Heard::Wait => assert!(listener.waker.standin_wait(5_000), "nobody woke it after {heard}"),
                other => panic!("{other:?}"),
            }
        }
    });
}

/// The one that comes after the last read and before it is on the list
#[test]
fn an_event_that_comes_while_it_looks_is_heard() {
    let world = World::new();
    let hose = hose(&world);
    let mut listener = Listener::new(&hose, "");
    let server = world.server.clone();
    let late = move || {
        let mut batch = batch();
        batch.events.push(event(0, 10));
        server.store.submit(batch).unwrap();
    };
    world.server.store.standin_after_events(Box::new(late));
    assert_eq!(listener.seqs(), positions(&world));
    assert_eq!(positions(&world).len(), 1);
}

#[test]
fn what_is_only_on_disk_is_read_on_another_thread() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 100);
    world.server.store.standin_cold_events();
    let all = positions(&world);
    let mut listener = Listener::new(&hose, "cursor=0");
    assert_eq!(listener.seqs_from_disk(100), all);
    assert_eq!(listener.next(), Heard::Wait);
    emit(&world, 3);
    assert!(listener.is_woken());
    assert_eq!(listener.seqs_from_disk(3), positions(&world)[100..]);
    // One that is forgotten while the disk is at it isn't passed over either.
    world.server.store.standin_forget(Position(all[50]));
    let mut old = Listener::new(&hose, &format!("cursor={}", all[10]));
    assert_eq!(old.next(), Heard::Wait);
    assert!(old.waker.standin_wait(5000));
    assert_eq!(old.next(), outdated());
    assert_eq!(old.seqs_from_disk(52), positions(&world));
}

#[test]
fn a_disk_that_fails_ends_the_stream() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 3);
    let mut listener = Listener::new(&hose, "cursor=0");
    world.server.store.standin_fail(true);
    let error = Heard::Error("InternalServerError".into(), "Internal Server Error".into());
    assert_eq!(listener.all(), [error, Heard::Closed(1008, "InternalServerError".into())]);
    world.server.store.standin_fail(false);
    assert_eq!(Listener::new(&hose, "cursor=0").seqs(), positions(&world));
}

#[test]
fn one_that_leaves_is_forgotten() {
    let world = World::new();
    let hose = hose(&world);
    let mut stays = Listener::new(&hose, "");
    let mut leaves = Listener::new(&hose, "");
    assert_eq!(stays.next(), Heard::Wait);
    assert_eq!(leaves.next(), Heard::Wait);
    let Listener { consumer, waker } = leaves;
    drop(consumer);
    emit(&world, 1);
    assert!(stays.is_woken());
    assert!(!waker.standin_wait(0));
}

#[test]
fn a_cursor_in_the_future_is_an_error() {
    let world = World::new();
    let hose = hose(&world);
    let refused = |cursor: u64| {
        let mut listener = Listener::new(&hose, &format!("cursor={cursor}"));
        assert_eq!(
            listener.all(),
            [
                Heard::Error("FutureCursor".into(), "Cursor in the future.".into()),
                Heard::Closed(1008, "FutureCursor".into())
            ]
        );
        assert_eq!(listener.next(), Heard::Closed(1008, "FutureCursor".into()));
    };
    // Nothing has ever happened.
    refused(1);
    emit(&world, 3);
    let last = *positions(&world).last().unwrap();
    refused(last + 1);
    refused((1 << 53) - 1);
    assert_eq!(Listener::new(&hose, &format!("cursor={last}")).all(), []);
}

/// The host lost its data, and its log begins further on than the one that the client has its cursor from. The client stays, hears that it may have missed something, and
/// gets all that comes. Whether it is there before the first event, reads for the first time after that, or comes later makes no difference.
/// The store gives them up after some minutes, and nobody has to stay in front of them until they are forgotten.
#[test]
fn whoever_comes_to_lost_events_hears_so_and_goes_on() {
    for is_cold in [false, true] {
        let world = World::new();
        let (store, hose) = (&world.server.store, hose(&world));
        emit(&world, 10);
        let all = positions(&world);
        for lost in [0, 3, 4, 9] {
            store.standin_lose(Position(all[lost]));
        }
        if is_cold {
            store.standin_cold_events();
        }
        let hears = |listener: &mut Listener, expected: &[Option<usize>]| {
            for number in expected {
                let expected = number.map_or(some_lost(), |number| Heard::Event("#test".into(), all[number]));
                let mut heard = listener.next();
                while heard == Heard::Wait {
                    assert!(listener.waker.standin_wait(5000), "nobody woke it before {expected:?}");
                    heard = listener.next();
                }
                assert_eq!(heard, expected, "{is_cold}");
            }
            assert_eq!(listener.next(), Heard::Wait);
        };
        let mut first = Listener::new(&hose, "cursor=0");
        hears(&mut first, &[None, Some(1), Some(2), None, Some(5), Some(6), Some(7), Some(8), None]);
        // Some come back from in front of them, from between them and from the last of them, and one when only a lost one is left.
        let rest = [None, Some(5), Some(6), Some(7), Some(8), None];
        for (from, expected) in [(2, &rest[..]), (3, &rest[..]), (4, &rest[1..]), (8, &rest[5..])] {
            hears(&mut Listener::new(&hose, &format!("cursor={}", all[from])), expected);
        }
        // It has heard of the last one, so it doesn't hear of it again.
        emit(&world, 1);
        let new = store.last_event().unwrap().0;
        assert!(first.waker.standin_wait(5000));
        assert_eq!(first.seqs_from_disk(1), [new]);
    }
}

/// While it reads, and with an old cursor: the first event within the limit may be a lost one.
#[test]
fn lost_events_are_no_end_for_whoever_was_away() {
    let world = World::new();
    let (store, config, hose) = (&world.server.store, &world.server.config, hose(&world));
    emit(&world, 5);
    store.standin_age(config.backfill_ms + 1000);
    emit(&world, 5);
    let all = positions(&world);
    let mut early = Listener::new(&hose, &format!("cursor={}", all[7]));
    assert_eq!(early.seqs(), all[8..]);
    for lost in [1, 5, 6] {
        store.standin_lose(Position(all[lost]));
    }
    for cursor in [0, all[0], all[3]] {
        let mut listener = Listener::new(&hose, &format!("cursor={cursor}"));
        assert_eq!(listener.next(), outdated(), "{cursor}");
        assert_eq!(listener.next(), some_lost(), "{cursor}");
        assert_eq!(listener.seqs(), all[7..], "{cursor}");
    }
    // If some are forgotten too, that is what it is told, as it has missed more than those.
    let mut slow = Listener::new(&hose, &format!("cursor={}", all[5]));
    store.standin_forget(Position(all[7]));
    assert_eq!(slow.next(), outdated());
    assert_eq!(slow.seqs(), all[8..]);
    let mut slow = Listener::new(&hose, "");
    emit(&world, 3);
    let new = positions(&world)[2..].to_vec();
    store.standin_lose(Position(new[1]));
    store.standin_forget(Position(new[0]));
    assert_eq!(before_the_cut(&mut slow), []);
    assert_eq!(early.next(), Heard::Error("ConsumerTooSlow".into(), "Stream consumer too slow".into()));
}

#[test]
fn a_cursor_from_an_earlier_life_gets_all_of_this_one() {
    let start = 1 << 40;
    for early in [0, 1, 2] {
        let world = World::new();
        world.server.store.standin_start(Position(start));
        let hose = hose(&world);
        for cursor in [start, start + 1, (1 << 53) - 1] {
            let future = Heard::Error("FutureCursor".into(), "Cursor in the future.".into());
            assert_eq!(Listener::new(&hose, &format!("cursor={cursor}")).all(), [future, Heard::Closed(1008, "FutureCursor".into())]);
        }
        let mut cursors = Vec::new();
        for cursor in [1, 77, start - 1] {
            let mut listener = Listener::new(&hose, &format!("cursor={cursor}"));
            if early == 1 {
                assert_eq!(listener.all(), [outdated()]);
            }
            cursors.push((cursor, listener));
        }
        // Whoever never had anything has missed nothing.
        let mut new = Listener::new(&hose, "cursor=0");
        if early == 1 {
            assert_eq!(new.all(), []);
        }
        emit(&world, 3);
        let all = positions(&world);
        assert!(all[0] > start);
        assert_eq!(new.seqs(), all);
        for (cursor, mut listener) in cursors {
            if early == 1 {
                assert!(listener.is_woken());
            } else {
                if early == 2 {
                    listener = Listener::new(&hose, &format!("cursor={cursor}"));
                }
                assert_eq!(listener.next(), outdated());
            }
            assert_eq!(listener.seqs(), positions(&world));
            emit(&world, 1);
            assert_eq!(listener.seqs().len(), 1);
        }
    }
}

#[test]
fn a_cursor_that_isnt_a_number_is_an_error() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 1);
    for (query, problem) in [
        ("cursor=abc", "Expected integer value type (got \"abc\")"),
        ("cursor=1.5", "Expected integer value type (got \"1.5\")"),
    ] {
        let message = format!("Invalid com.atproto.sync.subscribeRepos params: {problem}");
        assert_eq!(
            Listener::new(&hose, query).all(),
            [Heard::Error("InvalidRequest".into(), message), Heard::Closed(1008, "InvalidRequest".into())]
        );
    }
    for query in ["cursor=99999999999999999999", "cursor=1&cursor=2"] {
        let all = Listener::new(&hose, query).all();
        assert_eq!(all.len(), 2, "{query}");
        assert_eq!(all[1], Heard::Closed(1008, "InvalidRequest".into()));
    }
    assert_eq!(Listener::new(&hose, "cursor=-1").seqs(), positions(&world));
}

#[test]
fn an_old_cursor_starts_with_the_first_event_within_the_limit() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 5);
    world.server.store.standin_age(world.server.config.backfill_ms + 1000);
    let old = positions(&world);
    let last_old = *old.last().unwrap();
    // The one that is needed next is too old, and there is no newer one yet.
    let mut listener = Listener::new(&hose, &format!("cursor={}", old[2]));
    assert_eq!(listener.all(), [outdated()]);
    // Nothing is missing after the last one.
    assert_eq!(Listener::new(&hose, &format!("cursor={last_old}")).all(), []);

    emit(&world, 3);
    let new = positions(&world)[5..].to_vec();
    assert!(listener.is_woken());
    assert_eq!(listener.seqs(), new);
    for cursor in [0, 1, old[0], old[3]] {
        let mut listener = Listener::new(&hose, &format!("cursor={cursor}"));
        assert_eq!(listener.next(), outdated(), "{cursor}");
        assert_eq!(listener.seqs(), new);
    }
    assert_eq!(Listener::new(&hose, &format!("cursor={last_old}")).seqs(), new);
    assert_eq!(Listener::new(&hose, &format!("cursor={}", new[1])).seqs(), new[2..]);
}

/// More than it reads at once, and all of it too old
#[test]
fn none_of_many_old_events_is_sent() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 1000);
    world.server.store.standin_age(world.server.config.backfill_ms + 1000);
    let mut listener = Listener::new(&hose, "cursor=0");
    assert_eq!(listener.all(), [outdated()]);
    emit(&world, 1);
    assert_eq!(listener.seqs(), positions(&world)[1000..]);
}

/// It begins with the oldest event that anybody may still ask for, and that one gets too old at once. It is there for another hour.
#[test]
fn an_old_cursor_has_an_hour_to_read_what_it_begins_with() {
    const MINUTE: u64 = 60_000;
    let world = World::new();
    let hose = hose(&world);
    let (store, config) = (&world.server.store, &world.server.config);
    let pass = |by_ms| store.standin_pass(by_ms, config.keep_events_ms());
    emit(&world, 3);
    pass(MINUTE);
    // Two of these are too much for one read.
    let mut batch = batch();
    batch.events.extend((0..3).map(|_| event(0, 10_000)));
    store.submit(batch).unwrap();
    let all = positions(&world);
    pass(config.backfill_ms - MINUTE / 2);
    let begin = || {
        let mut listener = Listener::new(&hose, &format!("cursor={}", all[0]));
        assert_eq!(listener.next(), outdated());
        listener
    };
    let (mut quick, mut fair, mut slow, mut slower) = (begin(), begin(), begin(), begin());
    assert_eq!(quick.seqs(), all[3..]);
    assert_eq!(slow.next(), Heard::Event("#test".into(), all[3]));

    pass(59 * MINUTE);
    assert_eq!(fair.seqs(), all[3..]);
    // Whoever comes now is too late for them.
    assert_eq!(begin().seqs(), []);

    pass(2 * MINUTE);
    assert_eq!(before_the_cut(&mut slow), []);
    assert_eq!(before_the_cut(&mut slower), []);
    emit(&world, 1);
    assert_eq!(quick.seqs(), positions(&world));
}

/// An account whose events are hidden once it is deleted.
fn deletable(world: &World) -> u32 {
    let mut batch = batch();
    let number = world.server.store.reserve_account();
    batch.accounts.push((number, format!("did:web:{number}.example")));
    world.server.store.submit(batch).unwrap();
    number
}

fn delete(world: &World, number: u32) {
    let mut batch = batch();
    batch.deletions.push(number);
    world.server.store.submit(batch).unwrap();
}

/// The events that come before the end that everybody hears whose next event was forgotten.
#[track_caller]
fn before_the_cut(listener: &mut Listener) -> Vec<u64> {
    let mut heard = Vec::new();
    loop {
        match listener.next() {
            Heard::Event(_, seq) => heard.push(seq),
            last => {
                assert_eq!(last, Heard::Error("ConsumerTooSlow".into(), "Stream consumer too slow".into()));
                assert_eq!(listener.next(), Heard::Closed(1008, "ConsumerTooSlow".into()));
                return heard;
            }
        }
    }
}

#[test]
fn one_that_is_too_slow_is_told_so() {
    let world = World::new();
    let hose = hose(&world);
    let mut batch = batch();
    batch.events.extend((0..10).map(|_| event(0, 10_000)));
    world.server.store.submit(batch).unwrap();
    let all = positions(&world);
    let read_one = || {
        let mut listener = Listener::new(&hose, "cursor=0");
        assert_eq!(listener.next(), Heard::Event("#test".into(), all[0]));
        listener
    };
    let (mut slow, mut fair, mut quick) = (read_one(), read_one(), read_one());
    assert_eq!(quick.seqs(), all[1..]);
    // Each has read a page of one event, as two are too much for one.
    world.server.store.standin_forget(Position(all[0]));
    assert_eq!(fair.next(), Heard::Event("#test".into(), all[1]));
    world.server.store.standin_forget(Position(all[2]));
    emit(&world, 1);
    assert_eq!(before_the_cut(&mut slow), []);
    assert_eq!(before_the_cut(&mut fair), []);
    // It comes back with the last that it has, and hears that there is a gap, and then everything that is left.
    let mut again = Listener::new(&hose, &format!("cursor={}", all[1]));
    assert_eq!(again.next(), outdated());
    assert_eq!(again.seqs(), positions(&world));
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[2])).seqs(), positions(&world));
    assert_eq!(quick.seqs().len(), 1);
}

/// Also if it had read everything before, and if nothing is left by now
#[test]
fn one_that_sleeps_too_long_is_told_so() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 3);
    for is_left in [false, true] {
        let mut listeners = [Listener::new(&hose, "cursor=0"), Listener::new(&hose, "")];
        for listener in &mut listeners {
            while listener.next() != Heard::Wait {}
        }
        // This one hasn't been asked for anything yet.
        let mut late = Listener::new(&hose, "");
        emit(&world, 5);
        world.server.store.standin_forget(Position(*positions(&world).last().unwrap()));
        if is_left {
            emit(&world, 2);
        }
        for listener in &mut listeners {
            assert!(listener.is_woken());
            assert_eq!(before_the_cut(listener), []);
        }
        assert_eq!(before_the_cut(&mut late), []);
    }
}

/// http says so when the socket has taken nothing for too long, and throws away what waited there.
#[test]
fn one_whose_socket_is_stuck_is_told_so() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 5);
    let mut some_left = Listener::new(&hose, "cursor=0");
    assert_eq!(some_left.next(), Heard::Event("#test".into(), positions(&world)[0]));
    let mut waiting = Listener::new(&hose, "cursor=0");
    assert_eq!(waiting.seqs(), positions(&world));
    world.server.store.standin_cold_events();
    let mut reading = Listener::new(&hose, "cursor=0");
    assert_eq!(reading.next(), Heard::Wait);
    let mut unread = Listener::new(&hose, "cursor=0");
    assert_eq!(unread.next(), Heard::Wait);
    assert!(unread.waker.standin_wait(5000));
    for listener in [&mut some_left, &mut waiting, &mut reading, &mut unread] {
        assert!(listener.consumer.too_slow());
        assert_eq!(listener.consumer.held(), 0);
        assert_eq!(before_the_cut(listener), []);
    }
    // What the thread read for it changes nothing any more.
    assert!(reading.waker.standin_wait(5000));
    assert_eq!(reading.next(), Heard::Closed(1008, "ConsumerTooSlow".into()));
    // One that ends for another reason goes on with that.
    let mut future = Listener::new(&hose, &format!("cursor={}", positions(&world)[4] + 1));
    assert!(future.consumer.too_slow());
    assert_eq!(future.next(), Heard::Error("FutureCursor".into(), "Cursor in the future.".into()));
    assert!(future.consumer.too_slow());
    assert_eq!(future.next(), Heard::Closed(1008, "FutureCursor".into()));
}

#[test]
fn it_says_how_much_it_keeps() {
    let world = World::new();
    let hose = hose(&world);
    let mut batch = batch();
    batch.events.extend((0..10).map(|_| event(0, 10_000)));
    world.server.store.submit(batch).unwrap();
    // What the store has in memory, it has for everybody.
    let mut listener = Listener::new(&hose, "cursor=0");
    assert!(matches!(listener.consumer.next(50_000), Next::Data(_)));
    assert_eq!(listener.consumer.held(), 0);
    world.server.store.standin_cold_events();
    let mut listener = Listener::new(&hose, "cursor=0");
    assert_eq!(listener.consumer.held(), 0);
    let mut kept = Vec::new();
    for _ in 0..12 {
        match listener.consumer.next(50_000) {
            Next::Data(bytes) => {
                assert!(bytes.len() > 10_000 && listener.consumer.held() % bytes.len() == 0);
                kept.push(listener.consumer.held() / bytes.len());
            }
            Next::Wait => {
                // As much as it will be.
                assert_eq!(listener.consumer.held(), 50_000);
                assert!(listener.waker.standin_wait(5000));
            }
            _ => panic!("it ends"),
        }
    }
    assert_eq!(kept, [3, 2, 1, 0, 3, 2, 1, 0, 1]);
}

#[test]
fn a_cursor_from_before_what_was_forgotten_is_outdated() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 6);
    let all = positions(&world);
    world.server.store.standin_forget(Position(all[2]));
    // 0 too: it asks for everything.
    for cursor in [0, 1, all[0], all[1]] {
        let mut listener = Listener::new(&hose, &format!("cursor={cursor}"));
        assert_eq!(listener.next(), outdated(), "{cursor}");
        assert_eq!(listener.seqs(), all[3..]);
    }
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[2])).seqs(), all[3..]);
    // Nothing is left.
    world.server.store.standin_forget(Position(all[5]));
    let mut listener = Listener::new(&hose, &format!("cursor={}", all[4]));
    assert_eq!(listener.all(), [outdated()]);
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[5])).all(), []);
    emit(&world, 1);
    assert_eq!(listener.seqs(), positions(&world));
}

/// The events of an account that is deleted are gone too, but nobody misses those.
#[test]
fn what_is_hidden_is_no_loss() {
    let world = World::new();
    let hose = hose(&world);
    let number = deletable(&world);
    let submit = |account: u32, count: usize| {
        let mut batch = batch();
        batch.events.extend((0..count).map(|_| event(account, 10_000)));
        world.server.store.submit(batch).unwrap();
    };
    submit(0, 1);
    submit(number, 4);
    submit(0, 1);
    submit(number, 1);
    let all = positions(&world);
    let mut slow = Listener::new(&hose, "cursor=0");
    assert_eq!(slow.next(), Heard::Event("#test".into(), all[0]));
    let mut quick = Listener::new(&hose, "cursor=0");
    assert_eq!(quick.seqs(), all);
    delete(&world, number);
    let left = positions(&world);
    assert_eq!(left, [all[0], all[5]]);
    // It had only read the first one.
    assert_eq!(slow.seqs(), left[1..]);
    assert_eq!(Listener::new(&hose, "cursor=0").seqs(), left);
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[2])).seqs(), left[1..]);
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[5])).all(), []);
    // The last one is hidden, but no cursor from the future.
    assert_eq!(Listener::new(&hose, &format!("cursor={}", all[6])).all(), []);
    emit(&world, 1);
    assert_eq!((slow.seqs().len(), quick.seqs().len()), (1, 1));
}

/// A server that had no events for longer than it keeps them
#[test]
fn a_long_silence_is_no_loss() {
    let world = World::new();
    let hose = hose(&world);
    emit(&world, 3);
    let mut listener = Listener::new(&hose, "cursor=0");
    assert_eq!(listener.seqs().len(), 3);
    world.server.store.standin_forget(Position(*positions(&world).last().unwrap()));
    assert_eq!(listener.next(), Heard::Wait);
    let mut new = Listener::new(&hose, "");
    assert_eq!(new.next(), Heard::Wait);
    emit(&world, 2);
    assert!(listener.is_woken() && new.is_woken());
    assert_eq!((listener.seqs().len(), new.seqs().len()), (2, 2));
}

#[test]
fn whoever_is_gone_leaves_no_messages_behind() {
    let world = World::new();
    let hose = hose(&world);
    for _ in 0..1000 {
        let mut listener = Listener::new(&hose, "");
        assert_eq!(listener.next(), Heard::Wait);
    }
    // Only this test's server, its hose and nobody's consumer have it.
    assert_eq!(Arc::strong_count(&world.server), 2);
}

#[test]
fn only_so_many_consumers_are_connected() {
    let world = World::new();
    let hose = hose(&world);
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, vec![]);
    let mut open: Vec<Consumer> = (0..16).map(|_| hose.connect(client("192.0.2.1"), &[]).unwrap()).collect();
    assert!(hose.connect(client("192.0.2.1"), &[]).is_none());
    // Others don't notice, and they are no streams as those of an export are.
    open.extend((0..1008).map(|i| hose.connect(client(&format!("198.51.100.{}", i / 16)), &[]).unwrap()));
    assert!(hose.connect(client("203.0.113.1"), &[]).is_none());
    alice.get(&world, "getRepo").ok();
    drop(open.pop());
    let mut again = hose.connect(client("203.0.113.1"), &[("cursor".into(), "0".into())]).unwrap();
    again.start(Waker::standin());
    assert!(matches!(again.next(1), Next::Data(_)));
    assert!(hose.connect(client("203.0.113.2"), &[]).is_none());
    // One that ended with an error is counted until http lets it go.
    drop(again);
    assert!(hose.connect(client("192.0.2.1"), &[]).is_none());
    assert!(hose.connect(client("203.0.113.2"), &[]).is_some());
}
