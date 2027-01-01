//! What several people, the operator and whoever has stolen something do one after the other or at once, in any order, against a small model of who may still do what
//! (sequences/model.rs). After every step each credential that anybody ever got is tried, on a copy of the server that has only the rows, so nothing of what is tried counts for
//! the next step.
//!
//! A sequence is a list of `Step`s, which are only numbers. What they mean depends on what there is when they come: "the third session that still works". So one can leave some out
//! and the rest still means something, which is how a sequence that fails becomes a short one.

mod model;

use crate::accounts::steps::{Act, base32, give, put, row, rows, text};
use crate::expected;
use crate::oauth::methods;
use crate::oauth::proofs::Client;
use crate::oauth::pushes::{APP, form, nonce, proof, publish};
use crate::oauth::tokens::{new_verifier, request_uri};
use crate::world::{Ask, Net, Reply, World, dig, now_ms, reply};
use cbor::{Limits, Value};
use curve::{Curve, SecretKey};
use json::Json;
use model::{Action, Got, Id, Mail, Model, NEW, Use, Verdict};
use server::{Account, Allowed, Clock, Job, Mailed, OAUTH, Pauses, Route, Step as Next, route_for, sweep_warnings};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use store::{Position, Reads};

const MINUTE: u64 = 60 * 1000;
const HANDLES: [&str; 5] = ["alice.pds.test", "bob.pds.test", "carol.pds.test", "dora.pds.test", "erin.pds.test"];
const ADDRESSES: [&str; 6] = ["alice@example.com", "bob@example.com", "carol@example.com", "dora@example.com", "mallory@elsewhere.example", "old@elsewhere.example"];
const NETWORKS: [&str; 3] = ["192.0.2.1", "198.51.100.7", "2001:db8:1::1"];
/// Few, so that one that was somebody's is somebody's again.
const PASSWORDS: [&str; 6] = ["first-pass", "second-pass", "third-pass", "fourth-pass", "fifth-pass", "sixth-pass"];
/// What somebody types who guesses at a code. It's the first credential after the passwords.
const GUESS: Id = PASSWORDS.len();
const PROGRAMS: [&str; 3] = ["phone", "tv", "bot"];

// ---- What there is

/// What a credential is, beside its text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    Access,
    Refresh,
    Password,
    /// An app password
    Program,
    Mailed(Use),
    /// A code that no mail ever had
    Guess,
    /// The code that an app gets
    Login,
    AppAccess,
    AppRefresh,
    Service,
}

struct Secret {
    kind: Kind,
    text: String,
    /// The address that a code went to, or the verifier that belongs to a login.
    more: String,
}

/// What came of a request, or of what the thread did.
struct Seen {
    status: u16,
    /// Of an error
    name: String,
    view: Option<String>,
    got: Got,
    text: String,
    /// How many of the mails had gone out when this one was over. The next one after it hasn't caused them.
    mails_before: usize,
}

/// Mails and events that came since.
struct Since {
    mails: usize,
    events: Position,
}

/// Every credential that anybody got.
#[derive(Default)]
struct Known {
    secrets: Vec<Secret>,
    ids: BTreeMap<(Kind, String), Id>,
}

struct Play {
    world: World,
    /// Another server, which gets a copy of the rows for each try.
    copy: World,
    known: Known,
    /// What there may be. More than one if two requests came at once and nothing so far says in which order they counted.
    models: Vec<Model>,
    /// What was done, in words.
    story: Vec<String>,
}

/// Somebody who brings a DID, with the key that is in its document as long as they live elsewhere.
fn brought() -> (String, SecretKey) {
    let digest = hash::sha256(b"somebody who comes and goes");
    (format!("did:plc:{}", &base32(&digest)[..24]), SecretKey::from_bytes(Curve::K256, &digest).unwrap())
}

/// What the directory has of a DID that was brought: with this key, and living there.
fn lives(world: &World, did: &str, handle: &str, key: &str, home: &str) {
    let ours = world.server.config.rotation_key.public().to_did_key();
    let own = brought().1.public().to_did_key();
    let operation = format!(
        r#"{{"type":"plc_operation","rotationKeys":["{own}","{ours}"],"verificationMethods":{{"atproto":"{key}"}},"alsoKnownAs":["at://{handle}"],"services":{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"{home}"}}}},"prev":null,"sig":"AA"}}"#
    );
    let Ok(operation) = json::parse(operation.as_bytes(), &Limits::RECORD) else { unreachable!() };
    world.net.lock().unwrap().plc.insert(did.into(), vec![operation]);
}

/// They live elsewhere again, or still.
fn leaves(world: &World) {
    let (did, key) = brought();
    lives(world, &did, "somebody.example.zz", &key.public().to_did_key(), "https://old.example.zz");
}

fn new_world() -> World {
    let world = World::with(|config| config.has_oauth = true);
    publish(&world, APP);
    world
}

/// As if the process had ended and another one had started: it knows nothing but the rows.
fn forget(world: &mut World) {
    let server = Arc::get_mut(&mut world.server).expect("somebody still has the server");
    server.pauses = Mutex::new(Pauses::new());
    server.limits = server::Limits::new(false);
    server.documents = Mutex::new(server::Documents::new());
}

fn events_since(world: &World, position: Position) -> Vec<String> {
    let of = |event: &Value, name: &str| match event.get(name) {
        Some(Value::Text(text)) => text.clone(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    };
    let line = |(kind, event): (String, Value)| {
        let did = of(&event, if kind == "#commit" { "repo" } else { "did" });
        match kind.as_str() {
            "#account" if of(&event, "active") == "true" => format!("{did} #account active"),
            "#account" => format!("{did} #account {}", of(&event, "status")),
            "#identity" => format!("{did} #identity {}", of(&event, "handle")),
            _ => format!("{did} {kind}"),
        }
    };
    world.events_after(position).into_iter().map(line).collect()
}

impl Since {
    fn now(world: &World) -> Since {
        Since { mails: world.net.lock().unwrap().mails.len(), events: world.server.store.last_event().unwrap_or(Position(0)) }
    }
}

// ---- One request

/// One that is under way.
struct Run {
    nsid: &'static str,
    job: Job,
    /// What it wants, unless it has got that.
    wants: Option<Next>,
    reads: Reads,
    reply: Option<Reply>,
}

impl Run {
    fn new(ask: &Ask, route: &'static Route) -> Run {
        Run { nsid: route.nsid, job: ask.job_of(route), wants: None, reads: Reads::Cached, reply: None }
    }

    /// Gives it what it wants.
    fn prepare(&mut self, world: &World) {
        self.reads = match self.wants.take() {
            None => self.reads,
            Some(Next::Again) => Reads::Wait,
            Some(Next::Keep) => {
                assert!(self.job.keep(&world.server), "no room for a blob");
                Reads::Wait
            }
            Some(wants) => give(world, &mut self.job, wants, Act::Go),
        };
    }

    /// Goes on until it wants something else, or has its answer.
    fn go(&mut self, server: &server::Server) {
        let (next, batches) = store::standin_watch(|| self.job.run(server, self.reads));
        expected::check(self.nsid, &batches);
        match next {
            Next::Answer(response) | Next::Commit(_, response) => {
                self.job.clean(server);
                self.reply = Some(reply(response));
            }
            next => self.wants = Some(next),
        }
    }

    fn finish(mut self, world: &World) -> Reply {
        for _ in 0..100 {
            if let Some(reply) = self.reply.take() {
                return reply;
            }
            self.prepare(world);
            self.go(&world.server);
        }
        panic!("a job never ended");
    }
}

/// Lets two go on in turns, as `order` has it, and sometimes one in the middle of what the other does. With each answer comes how many mails there were by then.
fn both(world: &World, first: Run, second: Run, order: &[u32]) -> [(Reply, usize); 2] {
    let mut runs = [Some(first), Some(second)];
    let mut mails = [None, None];
    for turn in 0..200 {
        let number = order[turn % order.len()].wrapping_add(turn as u32 * 7);
        let is_done = |at: usize| runs[at].as_ref().unwrap().reply.is_some();
        let one = match (is_done(0), is_done(1)) {
            (true, true) => {
                // What nobody came by keeps nothing.
                world.server.store.standin_meanwhile(Box::new(|| ()));
                world.server.store.standin_after_view(1, Box::new(|| ()));
                let [first, second] = runs.map(|run| run.unwrap().reply.unwrap());
                return [(first, mails[0].unwrap()), (second, mails[1].unwrap())];
            }
            (true, false) => 1,
            (false, true) => 0,
            (false, false) => number as usize % 2,
        };
        let mut run = runs[one].take().unwrap();
        run.prepare(world);
        let how = number / 2 % 4;
        if how == 0 || runs[1 - one].as_ref().unwrap().reply.is_some() {
            run.go(&world.server);
        } else {
            let mut other = runs[1 - one].take().unwrap();
            other.prepare(world);
            let place = Arc::new(Mutex::new((Some(other), false)));
            let (shared, server) = (place.clone(), world.server.clone());
            let hook = Box::new(move || {
                let mut place = shared.lock().unwrap();
                // If nobody came by in time, the other one has gone on without this.
                if let Some(run) = &mut place.0 {
                    run.go(&server);
                    place.1 = true;
                }
            });
            match how {
                1 => world.server.store.standin_meanwhile(hook),
                2 => world.server.store.standin_after_view(1 + number / 8 % 3, hook),
                _ => world.server.store.standin_after_view_of(1 + number / 8 % 3, 1 + number / 32 % 3, hook),
            }
            run.go(&world.server);
            let mut place = place.lock().unwrap();
            runs[1 - one] = place.0.take();
        }
        runs[one] = Some(run);
        for (run, mails) in runs.iter().zip(&mut mails) {
            if mails.is_none() && run.as_ref().unwrap().reply.is_some() {
                *mails = Some(world.net.lock().unwrap().mails.len());
            }
        }
    }
    panic!("two jobs never ended");
}

// ---- What each step means

/// Numbers from which all of a step follows: what is done, by whom and with what, whether something else is done at the same time, and how the two get in each other's way.
type Step = [u16; 14];

/// How often each comes, of `WHAT`'s sum. The first few make what the others need.
const WHAT: [(u16, &str); 39] = [
    (4, "sign up"), (8, "sign in"), (4, "make app"), (3, "drop app"), (6, "renew"), (3, "sign out"),
    (5, "ask reset"), (6, "reset"), (5, "ask confirm"), (7, "confirm"), (4, "ask change"), (9, "change"),
    (4, "factor"), (3, "off"), (4, "on"), (3, "ask end"), (3, "end"), (3, "ask sign"), (3, "sign"), (4, "guess"), (2, "ask on"),
    (2, "rename"), (2, "write"), (2, "ask upload"), (5, "allow"), (4, "begin"), (3, "app renew"),
    (2, "app give"), (2, "upload"), (3, "set password"), (3, "set address"), (2, "set handle"), (4, "down"), (6, "up"), (2, "delete"),
    (8, "minutes"), (6, "warn"), (2, "restart"), (3, "days"),
];

/// What a step is for nothing without, or nearly so.
const NEEDS: [(&str, &[&str]); 11] = [
    ("factor", &["ask confirm", "confirm", "ask change"]), ("confirm", &["ask confirm"]), ("change", &["ask change"]), ("reset", &["ask reset"]), ("begin", &["allow"]), ("app renew", &["allow", "begin"]),
    ("app give", &["allow", "begin"]), ("sign", &["ask sign"]), ("end", &["ask end"]), ("upload", &["ask upload"]), ("up", &["down"]),
];

/// What goes by the same things: an address and its codes, passwords and what they open, names, and whether an account is there.
const TOGETHER: [&[&str]; 4] = [
    &["ask confirm", "confirm", "ask change", "change", "factor", "set address", "ask reset", "guess"],
    &["sign in", "make app", "drop app", "renew", "sign out", "reset", "set password", "allow", "begin", "app renew", "app give", "ask upload", "upload", "write"],
    &["sign up", "rename", "set handle", "sign in", "ask sign", "sign", "delete", "end"],
    &["off", "on", "down", "up", "ask end", "end", "delete", "sign in", "write"],
];

fn place_of(name: &str) -> usize {
    WHAT.iter().position(|what| what.1 == name).unwrap()
}

/// What a number means, as its place in `WHAT`.
fn kind_of(number: u16) -> usize {
    let mut at = number % WHAT.iter().map(|what| what.0).sum::<u16>();
    WHAT.iter().position(|what| if at < what.0 { true } else { at -= what.0; false }).unwrap()
}

/// Takes the numbers of a step one after the other.
struct Numbers<'a>(&'a [u16]);

impl Numbers<'_> {
    fn next(&mut self) -> usize {
        let (first, rest) = self.0.split_first().expect("a step has too few numbers");
        self.0 = rest;
        *first as usize
    }

    fn of<T: Clone>(&mut self, all: &[T]) -> Option<T> {
        let number = self.next();
        (!all.is_empty()).then(|| all[number % all.len()].clone())
    }

    /// Most of the time one of the good ones.
    fn mostly<T: Clone>(&mut self, good: &[T], all: &[T]) -> Option<T> {
        let number = self.next();
        let from = if number % 6 == 5 || good.is_empty() { all } else { good };
        (!from.is_empty()).then(|| from[number / 6 % from.len()].clone())
    }
}

/// How often each step came to what, in all sequences of this process.
static HEARD: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

fn hear(action: &Action, seen: &Seen, how: &str) {
    let name = format!("{action:?}").split(' ').next().unwrap().to_string();
    let with = if comes_with(action).is_some() { " with a code" } else { "" };
    *HEARD.lock().unwrap().entry(format!("{name}{with}{how}: {} {}", seen.status, seen.name)).or_default() += 1;
}

/// Whose account it is about.
fn account_of(model: &Model, action: &Action) -> Option<String> {
    match action {
        Action::SignIn { who, .. } | Action::Allow { who, .. } => model.who(who),
        Action::AskReset { address } => model.at_address(address),
        Action::End { did, .. } | Action::Down { did } | Action::Up { did } | Action::Delete { did } => Some(did.clone()),
        Action::SetPassword { did, .. } | Action::SetAddress { did, .. } | Action::SetHandle { did, .. } => Some(did.clone()),
        _ => model.whose.get(&of(action)?).cloned(),
    }
}

/// The token or the code that somebody comes with. None for a new account.
fn of(action: &Action) -> Option<Id> {
    match action {
        Action::Renew { refresh } | Action::SignOut { refresh } | Action::AppRenew { refresh } => Some(*refresh),
        Action::MakeApp { token, .. } | Action::DropApp { token, .. } | Action::AskConfirm { token } | Action::Confirm { token, .. } => Some(*token),
        Action::AskChange { token } | Action::Change { token, .. } | Action::Factor { token, .. } | Action::Off { token } | Action::On { token } => Some(*token),
        Action::AskEnd { token } | Action::AskSign { token } | Action::Sign { token, .. } | Action::Rename { token, .. } | Action::Write { token } => Some(*token),
        Action::AskUpload { token } | Action::AppGive { token } => Some(*token),
        Action::Upload { service } => Some(*service),
        Action::Begin { login } => Some(*login),
        Action::Reset { code, .. } => Some(*code),
        _ => None,
    }
}

impl Known {
    /// The number of a credential that somebody has or gets.
    fn id(&mut self, kind: Kind, text: &str, more: &str) -> Id {
        let next = self.secrets.len();
        let name = match kind {
            // Signed anew each time, though it is the same one.
            Kind::Refresh => claim(text, "jti"),
            // Two from one second may be the same, and what is what must not hang on the time.
            Kind::Access | Kind::AppAccess | Kind::Service => format!("{next} {text}"),
            _ => text.to_string(),
        };
        let id = *self.ids.entry((kind, name)).or_insert(next);
        if id == next {
            self.secrets.push(Secret { kind, text: text.into(), more: more.into() });
        }
        id
    }

    fn all(&self, is_one: impl Fn(Kind) -> bool) -> Vec<Id> {
        (0..self.secrets.len()).filter(|id| is_one(self.secrets[*id].kind)).collect()
    }

    /// What is done at the same time as this, most of the time to the same account or with something of it.
    fn choose_too(&self, model: &Model, first: &Action, numbers: &[u16], number: u16) -> Option<Action> {
        let did = account_of(model, first);
        let mut theirs = model.clone();
        if number % 4 > 0 && did.as_ref().is_some_and(|did| model.people.contains_key(did)) {
            theirs.people.retain(|other, _| Some(other) == did.as_ref());
        }
        self.choose(&theirs, numbers)
    }

    fn choose(&self, model: &Model, numbers: &[u16]) -> Option<Action> {
        let mut numbers = Numbers(numbers);
        let what = WHAT[kind_of(numbers.next() as u16)].1;
        // By who came first, and not by DID: most of these are others each time, and a seed has to mean the same again.
        let mut everybody: Vec<String> = Vec::new();
        for did in model.whose.values().chain([&brought().0]) {
            if !everybody.contains(did) {
                everybody.push(did.clone());
            }
        }
        let people: Vec<String> = everybody.iter().filter(|did| model.people.contains_key(*did)).cloned().collect();
        let persons = || people.iter().map(|did| &model.people[did]);
        let access = |takes: fn(model::By) -> bool| -> Vec<Id> {
            persons().flat_map(|person| person.access.iter().filter(|(_, by)| takes(**by)).map(|(id, _)| *id)).collect()
        };
        let owners = access(|by| by == model::By::Owner);
        let any = access(|_| true);
        let every = self.all(|kind| kind == Kind::Access);
        let codes = |what: Use| -> Vec<Id> { persons().filter_map(|person| person.codes.get(&what)).map(|code| code.id).collect() };
        let every_code = |what: Use| self.all(|kind| kind == Kind::Mailed(what));
        // A session of the owner of this code, if there is one
        let session = |code: Id| -> Option<Id> {
            let person = model.people.get(model.whose.get(&code)?)?;
            person.access.iter().find(|(_, by)| matches!(by, model::By::Owner | model::By::Down)).map(|(id, _)| *id)
        };
        let theirs = |token: Id| model.whose.get(&token).and_then(|did| model.people.get(did));
        let address = |token: Id| theirs(token).map_or(ADDRESSES[0].to_string(), |person| person.address.clone());
        let addresses = ADDRESSES.map(str::to_string);
        let handles = HANDLES.map(str::to_string);
        Some(match what {
            "sign up" => {
                let free = |all: &[String], is_free: &dyn Fn(&String) -> bool| all.iter().filter(|one| is_free(one)).cloned().collect::<Vec<_>>();
                let free_handles = free(&handles, &|handle| model.by_handle(handle).is_none());
                let free_addresses = free(&addresses, &|address| model.at_address(address).is_none());
                let (handle, address) = (numbers.mostly(&free_handles, &handles)?, numbers.mostly(&free_addresses, &addresses)?);
                let number = numbers.next();
                let is_new = |_: &String| !model.people.contains_key(&brought().0) || number % 7 == 0;
                let did = Some(brought().0).filter(is_new).filter(|_| number % 2 == 0);
                Action::SignUp { handle, address, password: number / 14 % PASSWORDS.len(), did }
            }
            "sign in" | "allow" => {
                // Whoever has a code for it comes back with that in half of all cases.
                let expected: Vec<String> = people.iter().filter(|did| model.people[*did].codes.contains_key(&Use::SignIn)).cloned().collect();
                let did = if expected.is_empty() || numbers.0[0] % 2 == 0 { numbers.mostly(&people, &everybody)? } else { numbers.of(&expected)? };
                let person = model.people.get(&did);
                let names = person.map_or(vec![did.clone()], |person| {
                    let first = person.held.as_ref().map(|held| held.first.clone());
                    [did.clone(), person.handle.clone(), person.address.clone()].into_iter().chain(first).collect()
                });
                let who = numbers.of(&names)?;
                let own: Vec<Id> = person.into_iter().map(|person| person.password).collect();
                let apps = person.into_iter().flat_map(|person| person.apps.values().map(|app| app.0));
                let mut good = own.clone();
                if what == "sign in" {
                    good.extend(apps);
                }
                let password = numbers.mostly(&good, &self.all(|kind| matches!(kind, Kind::Password | Kind::Program)))?;
                let waiting: Vec<Id> = person.and_then(|person| person.codes.get(&Use::SignIn)).map(|code| code.id).into_iter().collect();
                let number = numbers.next();
                let code = if waiting.is_empty() && number % 5 > 0 { None } else { Numbers(&[number as u16]).mostly(&waiting, &every_code(Use::SignIn)) };
                if what == "allow" { Action::Allow { who, password, code } } else { Action::SignIn { who, password, code, is_down_fine: number % 3 > 0 } }
            }
            "make app" => Action::MakeApp { token: numbers.mostly(&owners, &every)?, name: numbers.of(&PROGRAMS)?.into(), is_privileged: numbers.next() % 2 == 0 },
            "drop app" => {
                let has_one = |token: &Id| theirs(*token).is_some_and(|person| !person.apps.is_empty());
                let token = numbers.mostly(&any.iter().copied().filter(has_one).collect::<Vec<_>>(), &every)?;
                let names: Vec<String> = theirs(token).into_iter().flat_map(|person| person.apps.keys().cloned()).collect();
                Action::DropApp { token, name: numbers.mostly(&names, &PROGRAMS.map(str::to_string))? }
            }
            "renew" | "sign out" => {
                let good: Vec<Id> = persons().flat_map(|person| person.refresh.keys().copied()).collect();
                let refresh = numbers.mostly(&good, &self.all(|kind| kind == Kind::Refresh))?;
                if what == "renew" { Action::Renew { refresh } } else { Action::SignOut { refresh } }
            }
            "ask reset" => Action::AskReset { address: numbers.mostly(&persons().map(|person| person.address.clone()).collect::<Vec<_>>(), &addresses)? },
            "reset" => {
                let good: Vec<Id> = persons().flat_map(|person| person.resets.iter().map(|code| code.id)).collect();
                Action::Reset { code: numbers.mostly(&good, &every_code(Use::Reset))?, password: numbers.next() % PASSWORDS.len() }
            }
            "ask confirm" => Action::AskConfirm { token: numbers.mostly(&owners, &every)? },
            "ask change" => Action::AskChange { token: numbers.mostly(&owners, &every)? },
            "ask end" => Action::AskEnd { token: numbers.mostly(&owners, &every)? },
            "ask on" => {
                let token = numbers.of(&owners)?;
                match numbers.next() % 4 {
                    0 => Action::AskConfirm { token },
                    1 => Action::AskChange { token },
                    2 => Action::AskEnd { token },
                    _ => Action::AskSign { token },
                }
            }
            "ask sign" => Action::AskSign { token: numbers.mostly(&any, &every)? },
            "confirm" => {
                let code = numbers.mostly(&codes(Use::Confirm), &every_code(Use::Confirm))?;
                let token = numbers.mostly(&Vec::from_iter(session(code)), &every)?;
                Action::Confirm { token, address: if numbers.next() % 7 == 0 { self.secrets[code].more.clone() } else { address(token) }, code }
            }
            "sign" => {
                let code = numbers.mostly(&codes(Use::Sign), &every_code(Use::Sign))?;
                Action::Sign { token: numbers.mostly(&Vec::from_iter(session(code)), &every)?, code }
            }
            "guess" => {
                // At a code that somebody waits with.
                let waiting: Vec<(String, Use)> = people.iter().flat_map(|did| model.people[did].codes.keys().map(|what| (did.clone(), *what))).collect();
                let (did, what) = numbers.of(&waiting)?;
                let person = &model.people[&did];
                let token = session(person.codes[&what].id);
                match what {
                    Use::Confirm => Action::Confirm { token: token?, address: person.address.clone(), code: GUESS },
                    Use::Change => Action::Change { token: token?, address: numbers.of(&addresses)?, code: Some(GUESS) },
                    Use::Sign => Action::Sign { token: token?, code: GUESS },
                    Use::End => Action::End { did, password: person.password, code: GUESS },
                    _ => Action::SignIn { who: did, password: person.password, code: Some(GUESS), is_down_fine: true },
                }
            }
            "change" => {
                // With a code from a mail, or with the one from a warning, or without any.
                let back: Vec<Id> = persons().filter_map(|person| person.held.as_ref()?.back).collect();
                let good: Vec<Id> = codes(Use::Change).into_iter().chain(back).collect();
                let number = numbers.next();
                if number % 3 > 0 && !good.is_empty() {
                    let code = numbers.mostly(&good, &[every_code(Use::Change), every_code(Use::Back)].concat())?;
                    let token = numbers.mostly(&Vec::from_iter(session(code)), &every)?;
                    let own = self.secrets[code].more.clone();
                    let is_back = self.secrets[code].kind == Kind::Mailed(Use::Back);
                    let address = if is_back && number % 5 > 0 { own } else { numbers.of(&addresses)? };
                    Action::Change { token, address, code: Some(code) }
                } else {
                    let is_open = |token: &Id| theirs(*token).is_some_and(|person| !person.is_confirmed);
                    let token = numbers.mostly(&owners.iter().copied().filter(is_open).collect::<Vec<_>>(), &owners)?;
                    Action::Change { token, address: numbers.of(&addresses)?, code: None }
                }
            }
            "factor" => {
                let known = || owners.iter().copied().filter(|token| theirs(*token).is_some_and(|person| person.is_confirmed));
                let expected: Vec<Id> = known().filter(|token| theirs(*token).is_some_and(|person| person.wants_code && person.codes.contains_key(&Use::Change))).collect();
                let token = if expected.is_empty() || numbers.0[0] % 2 == 0 { numbers.mostly(&known().collect::<Vec<_>>(), &every)? } else { numbers.of(&expected)? };
                let is_on = !theirs(token).is_some_and(|person| person.wants_code);
                let waiting: Vec<Id> = theirs(token).and_then(|person| person.codes.get(&Use::Change)).map(|code| code.id).into_iter().collect();
                let number = numbers.next();
                let code = Some(number).filter(|_| !is_on && number % 4 > 0).and_then(|number| Numbers(&[number as u16]).mostly(&waiting, &every_code(Use::Change)));
                let address = if number / 20 % 5 == 0 { numbers.of(&addresses)? } else { address(token) };
                Action::Factor { token, address, is_on: is_on != (number % 5 == 0), code }
            }
            "off" => Action::Off { token: numbers.mostly(&any, &every)? },
            "on" => {
                let is_off = |token: &Id| theirs(*token).is_some_and(|person| person.is_off);
                Action::On { token: numbers.mostly(&owners.iter().copied().filter(is_off).collect::<Vec<_>>(), &every)? }
            }
            "end" => {
                let code = numbers.mostly(&codes(Use::End), &every_code(Use::End))?;
                let did = model.whose.get(&code)?.clone();
                let own: Vec<Id> = model.people.get(&did).into_iter().map(|person| person.password).collect();
                Action::End { did, password: numbers.mostly(&own, &self.all(|kind| matches!(kind, Kind::Password | Kind::Program)))?, code }
            }
            "rename" => {
                let token = numbers.mostly(&any, &every)?;
                Action::Rename { token, handle: numbers.of(&handles)? }
            }
            "write" | "ask upload" => {
                let apps = persons().flat_map(|person| person.grants.values().map(|grant| grant.access));
                let good: Vec<Id> = any.iter().copied().chain(apps).collect();
                let token = numbers.mostly(&good, &self.all(|kind| matches!(kind, Kind::Access | Kind::AppAccess)))?;
                if what == "write" { Action::Write { token } } else { Action::AskUpload { token } }
            }
            "upload" => {
                let good: Vec<Id> = persons().flat_map(|person| person.service.keys().copied()).collect();
                Action::Upload { service: numbers.mostly(&good, &self.all(|kind| kind == Kind::Service))? }
            }
            "begin" => {
                let good: Vec<Id> = persons().flat_map(|person| person.allowed.keys().copied()).collect();
                Action::Begin { login: numbers.mostly(&good, &self.all(|kind| kind == Kind::Login))? }
            }
            "app renew" | "app give" => {
                let grants = || persons().flat_map(|person| person.grants.values());
                if what == "app renew" {
                    let good: Vec<Id> = grants().map(|grant| grant.refresh).collect();
                    Action::AppRenew { refresh: numbers.mostly(&good, &self.all(|kind| kind == Kind::AppRefresh))? }
                } else {
                    // "Either token will do, also one that was replaced", as OAUTH.md says.
                    let good: Vec<Id> = grants().flat_map(|grant| [grant.access, grant.refresh].into_iter().chain(grant.old.iter().copied())).collect();
                    Action::AppGive { token: numbers.mostly(&good, &self.all(|kind| matches!(kind, Kind::AppRefresh | Kind::AppAccess)))? }
                }
            }
            "set password" => Action::SetPassword { did: numbers.mostly(&people, &everybody)?, password: numbers.next() % PASSWORDS.len() },
            "set address" => Action::SetAddress { did: numbers.mostly(&people, &everybody)?, address: numbers.of(&addresses)? },
            "set handle" => Action::SetHandle { did: numbers.mostly(&people, &everybody)?, handle: numbers.of(&handles)? },
            "down" => Action::Down { did: numbers.mostly(&people, &everybody)? },
            "up" => {
                let down: Vec<String> = people.iter().filter(|did| model.people[*did].is_down).cloned().collect();
                Action::Up { did: numbers.mostly(&down, &people)? }
            }
            "delete" => Action::Delete { did: numbers.mostly(&people, &everybody)? },
            "minutes" => Action::Minutes([2, 2, 7, 14][numbers.next() % 4]),
            "days" => Action::Minutes(72 * 60),
            "warn" => Action::Warn,
            _ => Action::Restart,
        })
    }
}

/// A member of what a token says.
fn claim(token: &str, name: &str) -> String {
    let part = crate::accounts::steps::base64url_bytes(token.split('.').nth(1).unwrap());
    text(&json::parse(&part, &Limits::RECORD).unwrap_or_else(|_| panic!("no claims")), name)
}

// ---- What is sent for it, and what comes

/// A request, and what belongs to a code that it may bring.
struct Request {
    ask: Ask,
    route: &'static Route,
    more: String,
}

fn oauth(world: &World, which: usize, path: &str, fields: &[(&str, &str)]) -> Request {
    let mut ask = Ask::post(path, &form(fields));
    let proof = proof(&Client::new(0), &format!("https://pds.test{path}"), Some(&nonce(world)));
    ask.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into()), ("DPoP".into(), proof)];
    Request { ask, route: &OAUTH[which], more: String::new() }
}

impl Known {
    fn text(&self, id: Id) -> &str {
        &self.secrets[id].text
    }

    /// `None`: it isn't a request.
    fn request(&self, world: &World, model: &Model, action: &Action) -> Option<Request> {
        let server = |method: &str, body: String| Ask::post(&format!("com.atproto.server.{method}"), &body);
        let poke = |method: &str, token: &Id| Ask::poke(&format!("com.atproto.server.{method}")).bearer(self.text(*token));
        let admin = |method: &str, body: String| Ask::post(&format!("com.atproto.admin.{method}"), &body).admin();
        let code = |name: &str, code: &Option<Id>| code.map_or(String::new(), |code| format!(r#","{name}":"{}""#, self.text(code)));
        let order = |did: &str, is_down: bool| crate::accounts::status::order(did, if is_down { crate::accounts::status::DOWN } else { crate::accounts::status::UP });
        let own = |ask: Ask, token: &Id| {
            if self.secrets[*token].kind == Kind::AppAccess { methods::by_with(&nonce(world), &ask, self.text(*token)) } else { ask.bearer(self.text(*token)) }
        };
        let ask = match action {
            Action::SignUp { handle, address, password, did } => {
                let more = did.as_ref().map_or(String::new(), |did| format!(r#","did":"{did}""#));
                let ask = server("createAccount", format!(r#"{{"handle":"{handle}","email":"{address}","password":"{}"{more}}}"#, self.text(*password)));
                match did {
                    None => ask,
                    Some(did) => {
                        let (_, key) = brought();
                        if world.server.store.account(did).is_none() {
                            leaves(world);
                        }
                        let now = now_ms() / 1000;
                        let claims = format!(r#"{{"iss":"{did}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"com.atproto.server.createAccount","jti":"x"}}"#, now + 60);
                        let Ok(claims) = json::parse(claims.as_bytes(), &Limits::RECORD) else { unreachable!() };
                        ask.bearer(&token::sign_service(&key, &claims))
                    }
                }
            }
            Action::SignIn { who, password, code: typed, is_down_fine } => {
                let more = code("authFactorToken", typed);
                server("createSession", format!(r#"{{"identifier":"{who}","password":"{}","allowTakendown":{is_down_fine}{more}}}"#, self.text(*password)))
            }
            Action::Renew { refresh } => poke("refreshSession", refresh),
            Action::SignOut { refresh } => poke("deleteSession", refresh),
            Action::MakeApp { token, name, is_privileged } => server("createAppPassword", format!(r#"{{"name":"{name}","privileged":{is_privileged}}}"#)).bearer(self.text(*token)),
            Action::AlmostMakeApp { token } => server("createAppPassword", "{}".into()).bearer(self.text(*token)),
            Action::DropApp { token, name } => server("revokeAppPassword", format!(r#"{{"name":"{name}"}}"#)).bearer(self.text(*token)),
            Action::Names { token } => Ask::get("com.atproto.server.listAppPasswords", "").bearer(self.text(*token)),
            Action::AskReset { address } => server("requestPasswordReset", format!(r#"{{"email":"{address}"}}"#)),
            Action::Reset { code, password } => server("resetPassword", format!(r#"{{"token":"{}","password":"{}"}}"#, self.text(*code), self.text(*password))),
            Action::AskConfirm { token } => poke("requestEmailConfirmation", token),
            Action::Confirm { token, address, code } => {
                server("confirmEmail", format!(r#"{{"email":"{address}","token":"{}"}}"#, self.text(*code))).bearer(self.text(*token))
            }
            Action::AskChange { token } => poke("requestEmailUpdate", token),
            Action::Change { token, address, code: typed } => server("updateEmail", format!(r#"{{"email":"{address}"{}}}"#, code("token", typed))).bearer(self.text(*token)),
            Action::Factor { token, address, is_on, code: typed } => {
                server("updateEmail", format!(r#"{{"email":"{address}","emailAuthFactor":{is_on}{}}}"#, code("token", typed))).bearer(self.text(*token))
            }
            Action::Off { token } => server("deactivateAccount", "{}".into()).bearer(self.text(*token)),
            Action::On { token } => poke("activateAccount", token),
            Action::AskEnd { token } => poke("requestAccountDelete", token),
            Action::End { did, password, code } => server("deleteAccount", format!(r#"{{"did":"{did}","password":"{}","token":"{}"}}"#, self.text(*password), self.text(*code))),
            Action::AskSign { token } => Ask::poke("com.atproto.identity.requestPlcOperationSignature").bearer(self.text(*token)),
            Action::Sign { token, code } => Ask::post("com.atproto.identity.signPlcOperation", &format!(r#"{{"token":"{}"}}"#, self.text(*code))).bearer(self.text(*token)),
            Action::Rename { token, handle } => Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"{handle}"}}"#)).bearer(self.text(*token)),
            Action::Write { token } => {
                let did = model.whose.get(token).map_or("", String::as_str);
                own(Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#)), token)
            }
            Action::Show { token } => Ask::get("com.atproto.server.getSession", "").bearer(self.text(*token)),
            Action::Chat { token } => Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:chat.zz&lxm=chat.bsky.convo.sendMessage").bearer(self.text(*token)),
            Action::AskUpload { token } => {
                let query = format!("aud=did:web:pds.test&lxm=com.atproto.repo.uploadBlob&exp={}", now_ms() / 1000 + 3000);
                own(Ask::get("com.atproto.server.getServiceAuth", &query), token)
            }
            Action::Upload { service } => Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(self.text(*service)),
            Action::Allow { who, password, code } => {
                let verifier = new_verifier();
                let uri = request_uri(world, APP, "atproto transition:generic", &verifier);
                let mut fields = vec![("client_id", APP), ("request_uri", &uri), ("identifier", who), ("password", self.text(*password)), ("answer", "allow")];
                fields.extend(code.map(|code| ("code", self.text(code))));
                let mut ask = Ask::post("/oauth/authorize", &form(&fields));
                let headers = [("Content-Type", "application/x-www-form-urlencoded"), ("Origin", "https://pds.test"), ("Sec-Fetch-Site", "same-origin"), ("Sec-Fetch-Dest", "document")];
                ask.headers = headers.map(|(name, value)| (name.to_string(), value.to_string())).to_vec();
                return Some(Request { ask, route: &OAUTH[2], more: verifier });
            }
            Action::Begin { login } => {
                let login = &self.secrets[*login];
                let fields = [("grant_type", "authorization_code"), ("client_id", APP), ("code", &login.text), ("redirect_uri", "https://app.zz/cb"), ("code_verifier", &login.more)];
                return Some(oauth(world, 3, "/oauth/token", &fields));
            }
            Action::AppRenew { refresh } => return Some(oauth(world, 3, "/oauth/token", &[("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", self.text(*refresh))])),
            Action::AppGive { token } => return Some(oauth(world, 4, "/oauth/revoke", &[("client_id", APP), ("token", self.text(*token))])),
            Action::SetPassword { did, password } => admin("updateAccountPassword", format!(r#"{{"did":"{did}","password":"{}"}}"#, self.text(*password))),
            Action::SetAddress { did, address } => admin("updateAccountEmail", format!(r#"{{"account":"{did}","email":"{address}"}}"#)),
            Action::SetHandle { did, handle } => admin("updateAccountHandle", format!(r#"{{"did":"{did}","handle":"{handle}"}}"#)),
            Action::Down { did } => order(did, true),
            Action::Up { did } => order(did, false),
            Action::Delete { did } => admin("deleteAccount", format!(r#"{{"did":"{did}"}}"#)),
            Action::Look { did } => Ask::get("com.atproto.admin.getAccountInfo", &format!("did={did}")).admin(),
            Action::State { did } => Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={did}")).admin(),
            Action::Public { did } => Ask::get("com.atproto.sync.getRepoStatus", &format!("did={did}")),
            Action::Minutes(_) | Action::Warn | Action::Restart => return None,
        };
        let route = route_for(&ask.nsid);
        Some(Request { ask, route, more: String::new() })
    }

    /// What an answer says, and what somebody has from it.
    fn see(&mut self, action: &Action, more: &str, reply: Reply) -> Seen {
        let mut seen = Seen { status: reply.status, name: String::new(), view: None, got: Got { mails: Some(Vec::new()), ..Got::default() }, text: reply.text(), mails_before: 0 };
        if let Some(place) = reply.headers.get("location") {
            if let Some((_, code)) = place.split_once("&code=") {
                seen.got.other = Some(self.id(Kind::Login, code, more));
            }
            return seen;
        }
        if !reply.body.starts_with(b"{") {
            return seen;
        }
        if reply.has("error") {
            seen.name = reply.at("error");
            return seen;
        }
        if reply.has("accessJwt") {
            seen.got.access = Some(self.id(Kind::Access, &reply.at("accessJwt"), ""));
            seen.got.refresh = Some(self.id(Kind::Refresh, &reply.at("refreshJwt"), ""));
        }
        if reply.has("access_token") {
            seen.got.access = Some(self.id(Kind::AppAccess, &reply.at("access_token"), ""));
            seen.got.refresh = Some(self.id(Kind::AppRefresh, &reply.at("refresh_token"), ""));
        }
        let said = |name: &str| if reply.has(name) { reply.at(name) } else { "none".into() };
        match action {
            Action::SignUp { .. } => seen.got.did = Some(reply.at("did")),
            Action::MakeApp { .. } => seen.got.other = Some(self.id(Kind::Program, &reply.at("password"), "")),
            Action::AskUpload { .. } => seen.got.other = Some(self.id(Kind::Service, &reply.at("token"), "")),
            Action::SignIn { .. } | Action::Renew { .. } | Action::Show { .. } => {
                let state = if said("active") == "true" { "active".to_string() } else { said("status") };
                seen.view = Some(format!("{} {} {} {} {state}", said("handle"), said("email"), said("emailConfirmed"), said("emailAuthFactor")));
            }
            Action::AskChange { .. } => seen.view = Some(said("tokenRequired")),
            Action::Look { .. } => seen.view = Some(format!("{} {} {} {}", said("handle"), said("email"), reply.has("emailConfirmedAt"), reply.has("deactivatedAt"))),
            Action::Public { .. } => seen.view = Some(format!("{} {}", said("active"), said("status"))),
            Action::State { .. } => seen.view = Some(format!("{} {}", said("takedown/applied"), said("deactivated/applied"))),
            Action::Names { .. } => {
                let Some(Json::Array(all)) = dig(&reply.json(), "passwords") else { panic!("no list") };
                let mut names: Vec<String> = all.iter().map(|one| format!("{} {}", text(one, "name"), one.get("privileged") == Some(&Json::Bool(true)))).collect();
                names.sort();
                seen.view = Some(names.join(", "));
            }
            _ => {}
        }
        seen
    }

    /// The mails that went out since then, and the codes in them.
    fn mails(&mut self, world: &World, since: &Since) -> Vec<Mail> {
        let new: Vec<Json> = world.net.lock().unwrap().mails[since.mails..].to_vec();
        let mut found = Vec::new();
        for mail in new {
            let (to, subject, body) = (text(&mail, "to"), text(&mail, "subject"), text(&mail, "text"));
            let (what, code) = match subject.strip_prefix("Your pds.test ").and_then(|rest| rest.split_once(" code is ")) {
                Some((what, code)) => {
                    let all = [("email confirmation", Use::Confirm), ("email update", Use::Change), ("sign-in", Use::SignIn), ("account deletion", Use::End), ("PLC update", Use::Sign), ("password reset", Use::Reset)];
                    (all.iter().find(|one| one.0 == what).unwrap_or_else(|| panic!("a mail about {what}")).1, Some(code.to_string()))
                }
                None => {
                    let is_code = |line: &&str| line.len() == 11 && line.as_bytes()[5] == b'-' && !line.contains(' ');
                    (Use::Back, body.lines().find(is_code).map(str::to_string))
                }
            };
            let code = code.map(|code| self.id(Kind::Mailed(what), &code, &to));
            found.push(Mail { number: found.len(), to, what, code });
        }
        found
    }
}

/// What a request may cause a mail for.
fn asks_for(action: &Action) -> Option<Use> {
    match action {
        Action::AskReset { .. } => Some(Use::Reset),
        Action::AskConfirm { .. } => Some(Use::Confirm),
        Action::AskChange { .. } | Action::Factor { code: None, .. } => Some(Use::Change),
        Action::AskEnd { .. } => Some(Use::End),
        Action::AskSign { .. } => Some(Use::Sign),
        Action::SignIn { code: None, .. } | Action::Allow { code: None, .. } => Some(Use::SignIn),
        _ => None,
    }
}

/// The code from a mail that somebody comes with.
fn comes_with(action: &Action) -> Option<(Id, Use)> {
    match action {
        Action::Reset { code, .. } => Some((*code, Use::Reset)),
        Action::Confirm { code, .. } => Some((*code, Use::Confirm)),
        Action::Change { code: Some(code), .. } | Action::Factor { code: Some(code), .. } => Some((*code, Use::Change)),
        Action::End { code, .. } => Some((*code, Use::End)),
        Action::Sign { code, .. } => Some((*code, Use::Sign)),
        Action::SignIn { code: Some(code), .. } | Action::Allow { code: Some(code), .. } => Some((*code, Use::SignIn)),
        _ => None,
    }
}

/// Whether this is what the model says, one after the other in this order, and the model afterwards. Of two at once, the mail of one may have gone out before the other one came in
/// between. Then it is refused, or another mail follows, and the code of the first one is worth nothing: the tries afterwards show whether that is so.
fn fits(first: &Model, done: &[(&Action, &Seen)], mails: &[Mail], events: &[String]) -> Result<Model, String> {
    let mut model = first.clone();
    let mut may_be_late: Vec<Use> = Vec::new();
    let (mut mails, mut told, mut passed) = (mails.to_vec(), Vec::new(), 0);
    // One request sends one mail. Only if its code is over meanwhile another one follows: by a new password or a takedown, or as somebody has used it or set the address anew.
    for (action, _) in done {
        let Some(what) = asks_for(action) else { continue };
        let sent = mails.iter().filter(|mail| mail.what == what).count();
        let asked = done.iter().filter(|(action, _)| asks_for(action) == Some(what)).count();
        let is_used = done.iter().any(|(action, _)| comes_with(action).is_some_and(|code| code.1 == what) || matches!(action, Action::SetAddress { .. } | Action::Change { code: Some(_), .. }));
        if sent > asked && what != Use::Reset && !is_used {
            return Err(format!("{sent} mails for {what:?}, and {asked} asked for one"));
        }
    }
    for (action, seen) in done {
        let mut got = seen.got.clone();
        // "A new password ends all that were mailed before it", also if they aren't written down yet.
        let (early, late): (Vec<Mail>, Vec<Mail>) = mails.into_iter().partition(|mail| mail.what == Use::Reset && mail.number < passed);
        got.mails = Some(late);
        let before = model.clone();
        let answer = model.act(action, &mut got);
        mails = early.into_iter().chain(got.mails.unwrap()).collect();
        if seen.status == 200 && matches!(action, Action::Reset { .. } | Action::SetPassword { .. }) {
            passed = seen.mails_before;
        }
        let is_so = match answer.verdict {
            Verdict::Fine => [200, 303].contains(&seen.status) && seen.name.is_empty(),
            Verdict::No(0, _) => (400..500).contains(&seen.status),
            Verdict::No(status, names) => seen.status == status && (names.is_empty() || names.split('|').any(|name| name == seen.name)),
            Verdict::Unclear => true,
        };
        let said = format!("the answer is {} {}", seen.status, if seen.view.is_some() { seen.view.clone().unwrap() } else { seen.text.chars().take(200).collect() });
        if let Some(wrong) = answer.wrong {
            return Err(format!("{action:?}: {wrong}, and {said}"));
        }
        if !is_so {
            return Err(format!("{action:?} should be {:?}, and {said}", answer.verdict));
        }
        if answer.verdict == Verdict::Fine && answer.view.is_some() && answer.view != seen.view {
            return Err(format!("{action:?} should say {:?}, and {said}", answer.view.unwrap()));
        }
        if let Action::Delete { did } | Action::End { did, .. } = action
            && seen.status == 200
            && !model.people.contains_key(did)
            && before.people.contains_key(did)
        {
            // Whatever was told of the account goes with it.
            told.retain(|event: &String| !event.starts_with(did.as_str()));
        }
        told.extend(answer.events);
        if done.len() > 1 {
            may_be_late.extend(asks_for(action));
        }
    }
    for what in may_be_late {
        if let Some(at) = mails.iter().position(|mail| mail.what == what) {
            let mail = mails.remove(at);
            model.lost(&mail, first.at_address(&mail.to).or_else(|| model.at_address(&mail.to)));
        }
    }
    if !mails.is_empty() {
        return Err(format!("{:?} should have mailed nothing (more), but did: {mails:?}", done.iter().map(|one| one.0).collect::<Vec<_>>()));
    }
    if told != events {
        return Err(format!("{:?} should have told {told:?}, but told {events:?}", done.iter().map(|one| one.0).collect::<Vec<_>>()));
    }
    Ok(model)
}

// ---- Two at once

/// Whether this may be what somebody hears because of the other one, without any effect: "try again", or that a name is taken which the other one is just asking for.
fn is_in_the_way(seen: &Seen, action: &Action, other: &Action) -> bool {
    let names = |action: &Action| -> Vec<String> {
        match action {
            Action::SignUp { handle, address, .. } => vec![handle.clone(), address.clone()],
            Action::Change { address, .. } | Action::SetAddress { address, .. } | Action::Factor { address, .. } => vec![address.clone()],
            Action::Rename { handle, .. } | Action::SetHandle { handle, .. } => vec![handle.clone()],
            _ => Vec::new(),
        }
    };
    let others = names(other);
    // Two changes of one DID would end in one that the directory refuses.
    let is_one_did = seen.text.contains("Another request is changing the identity of this account");
    [429, 503].contains(&seen.status) || is_one_did || seen.status == 400 && names(action).iter().any(|name| others.contains(name))
}

/// All that there may be after both, or why it can't be.
fn fits_both(model: &Model, first: (&Action, &Seen), second: (&Action, &Seen), mails: &[Mail], events: &[String]) -> Result<Vec<Model>, String> {
    let is_one = account_of(model, first.0).is_some_and(|did| Some(did) == account_of(model, second.0));
    let (mut found, mut wrong): (Vec<Model>, Vec<String>) = (Vec::new(), Vec::new());
    for (one, two) in [(first, second), (second, first)] {
        match fits(model, &[one, two], mails, events) {
            Ok(model) => found.push(model),
            Err(why) => wrong.push(why),
        }
        if is_in_the_way(one.1, one.0, two.0) {
            // What was mailed for it is worth nothing then, which the tries afterwards show.
            found.extend(fits(model, &[two], mails, events));
            for (at, mail) in mails.iter().enumerate() {
                let others: Vec<Mail> = mails.iter().enumerate().filter(|(other, _)| *other != at).map(|(_, mail)| mail.clone()).collect();
                if let Ok(mut model) = fits(model, &[two], &others, events) {
                    model.lost(mail, model.at_address(&mail.to));
                    found.push(model);
                }
            }
        }
        // "Somebody else's request is just sending one", as DESIGN.md says, also if that one doesn't get to it.
        let is_usual = one.1.status == 200 || ["AuthFactorTokenRequired", "TokenRequired"].contains(&one.1.name.as_str());
        if is_one && is_usual && asks_for(one.0).is_some() && asks_for(one.0) == asks_for(two.0) {
            found.extend(fits(model, &[two], mails, events));
        }
        // The operator sets the address that the account has already, and has looked for its codes before this one was written down. It went to the right mailbox, so DESIGN.md lets it be.
        if let (Some(what), Action::SetAddress { did, address }) = (asks_for(one.0), two.0)
            && account_of(model, one.0).as_ref() == Some(did)
            && model.people.get(did).is_some_and(|person| person.address == *address)
            && let Ok(between) = fits(model, &[one], mails, &[])
            && let Ok(mut after) = fits(&between, &[two], &[], events)
        {
            after.keep_code(&between, did, what);
            found.push(after);
        }
        // Whose handle this is may have been looked up before the other one changed it. The password is that account's, and the answer has its new handle.
        if let Action::SignIn { who, password, code, is_down_fine } = one.0
            && matches!(two.0, Action::Rename { .. } | Action::SetHandle { .. })
            && let Some(did) = model.by_handle(who)
        {
            let by_did = Action::SignIn { who: did, password: *password, code: *code, is_down_fine: *is_down_fine };
            found.extend(fits(model, &[two, (&by_did, one.1)], mails, events));
        }
        // Somebody whose account goes or is taken down right after the look at the token hears that there is none (docs/SURFACE.md).
        if is_one && one.1.name == "AccountNotFound" && matches!(two.0, Action::Down { .. } | Action::Delete { .. } | Action::End { .. }) {
            found.extend(fits(model, &[two], mails, events));
        }
        // Or the session ends between that look and the one at the account. DESIGN.md says that nothing is written then, and that an answer which was right a moment before may still go out.
        if let Some(token) = of(one.0)
            && let Ok(mut after) = fits(model, &[two], mails, events)
            && after.keep_session(model, token)
            && let Ok(mut same) = fits(&after, &[one], &[], &[])
            && (one.1.status >= 400 || same == after)
        {
            same.end_session(token);
            found.push(same);
        }
    }
    // Whoever comes with the right code has read the mail. So its pause is over, also if the other one has made the code worthless in between.
    for (action, seen) in [first, second] {
        if seen.status >= 400
            && let Some((code, what)) = comes_with(action)
        {
            let mut read = found.clone();
            read.iter_mut().for_each(|after| after.was_read(model, code, what));
            found.extend(read);
        }
    }
    let mut different: Vec<Model> = Vec::new();
    for model in found {
        if !different.contains(&model) {
            different.push(model);
        }
    }
    if different.is_empty() { Err(format!("at once, and neither order fits: {}", wrong.join("; or "))) } else { Ok(different) }
}

// ---- What still works

/// Whether the texts say what comes of it.
fn is_clear(model: &Model, action: &Action) -> bool {
    model.clone().act(action, &mut Got::nothing_yet()).verdict != Verdict::Unclear
}

impl Known {
    /// Each credential that there ever was, with what it is for, and what everybody can see.
    fn tries(&self, model: &Model) -> Vec<Action> {
        let mut tries = Vec::new();
        let mut everybody: Vec<&String> = model.whose.values().collect();
        everybody.sort();
        everybody.dedup();
        for did in &everybody {
            tries.extend([Action::Look { did: did.to_string() }, Action::State { did: did.to_string() }, Action::Public { did: did.to_string() }]);
            for password in self.all(|kind| matches!(kind, Kind::Password | Kind::Program)) {
                tries.push(Action::SignIn { who: did.to_string(), password, code: None, is_down_fine: true });
            }
        }
        for address in ADDRESSES {
            tries.push(Action::AskReset { address: address.into() });
        }
        for handle in HANDLES {
            let password = model.by_handle(handle).map_or(0, |did| model.people[&did].password);
            tries.push(Action::SignIn { who: handle.into(), password, code: None, is_down_fine: false });
        }
        for (id, secret) in self.secrets.iter().enumerate() {
            let person = model.whose.get(&id).and_then(|did| model.people.get(did));
            // A session that this code's owner has, or any if they have none
            let session = |takes: fn(model::By) -> bool| person.and_then(|person| person.access.iter().find(|(_, by)| takes(**by)).map(|(id, _)| *id));
            let owner = session(|by| by == model::By::Owner);
            let address = secret.more.clone();
            match secret.kind {
                Kind::Access => {
                    tries.extend([Action::Show { token: id }, Action::Names { token: id }, Action::AlmostMakeApp { token: id }, Action::Chat { token: id }, Action::Write { token: id }]);
                    tries.push(Action::AskSign { token: id });
                }
                Kind::Refresh => tries.push(Action::Renew { refresh: id }),
                Kind::Password | Kind::Program | Kind::Guess => {}
                Kind::Mailed(Use::Reset) => tries.push(Action::Reset { code: id, password: 0 }),
                Kind::Mailed(Use::Confirm) => tries.extend(owner.map(|token| Action::Confirm { token, address, code: id })),
                Kind::Mailed(Use::Change) => {
                    tries.extend(owner.map(|token| Action::Change { token, address: "new@elsewhere.example".into(), code: Some(id) }));
                }
                Kind::Mailed(Use::Back) => tries.extend(owner.map(|token| Action::Change { token, address, code: Some(id) })),
                Kind::Mailed(Use::Sign) => tries.extend(session(|by| matches!(by, model::By::Owner | model::By::Down)).map(|token| Action::Sign { token, code: id })),
                Kind::Mailed(Use::SignIn) => {
                    if let Some(person) = person {
                        tries.push(Action::SignIn { who: person.handle.clone(), password: person.password, code: Some(id), is_down_fine: true });
                    }
                }
                Kind::Mailed(Use::End) => tries.extend(person.map(|person| Action::End { did: model.whose[&id].clone(), password: person.password, code: id })),
                Kind::Login => tries.push(Action::Begin { login: id }),
                Kind::AppAccess => tries.push(Action::Write { token: id }),
                Kind::AppRefresh => tries.push(Action::AppRenew { refresh: id }),
                Kind::Service => tries.push(Action::Upload { service: id }),
            }
        }
        tries
    }
}

/// Whether an address and a handle that nobody has can be had. One of them after each step, by turns, since each such try needs a server of its own.
fn names(model: &Model, step: usize) -> Vec<Action> {
    let new = |handle: &str, address: &str| vec![Action::SignUp { handle: handle.into(), address: address.into(), password: 0, did: None }];
    let (address, handle) = (ADDRESSES[step / 2 % ADDRESSES.len()], HANDLES[step / 2 % HANDLES.len()]);
    if step % 2 == 0 && model.at_address(address).is_none() {
        new("frank.pds.test", address)
    } else if step % 2 == 1 && model.by_handle(handle).is_none() {
        new(handle, "frank@example.com")
    } else {
        Vec::new()
    }
}

/// Makes everything older that a mail or an app has brought.
fn pass(world: &World, minutes: u64) {
    let ms = minutes * MINUTE;
    for (number, _) in world.server.store.accounts_after(None, 1000) {
        let mut new: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
        for (key, value) in rows(world, number, "m/") {
            let mut code = Mailed::read(&value).unwrap();
            code.created -= ms;
            if let Some(seed) = &mut code.seed {
                seed.first -= ms;
            }
            new.push((key.into_bytes(), Some(code.write())));
        }
        let mut account = Account::read(&row(world, number, b"a/").unwrap()).unwrap();
        if let Some(change) = &mut account.readdressed
            && let Clock::Runs(at) = &mut change.clock
        {
            *at -= ms;
            new.push((b"a/".to_vec(), Some(account.write())));
        }
        if !new.is_empty() {
            put(world, number, new);
        }
    }
    let mut new = Vec::new();
    for (key, value) in rows(world, 0, "o/q/") {
        if let Some(mut allowed) = Allowed::read(&value) {
            allowed.at -= ms;
            new.push((key.into_bytes(), Some(allowed.write())));
        }
    }
    if !new.is_empty() {
        put(world, 0, new);
    }
    *world.server.pauses.lock().unwrap() = Pauses::new();
}

fn nothing() -> Seen {
    Seen { status: 200, name: String::new(), view: None, got: Got { mails: Some(Vec::new()), ..Got::default() }, text: String::new(), mails_before: 0 }
}

impl Play {
    fn new() -> Play {
        let mut known = Known::default();
        for password in PASSWORDS {
            known.id(Kind::Password, password, "");
        }
        assert_eq!(known.id(Kind::Guess, "AAAAA-AAAAA", ""), GUESS);
        Play { world: new_world(), copy: new_world(), known, models: vec![Model::default()], story: Vec::new() }
    }

    /// The other server has what the first one has, and has only just started.
    fn renew_copy(&mut self) {
        let server = Arc::get_mut(&mut self.copy.server).expect("somebody still has the copy");
        server.store = self.world.server.store.standin_copy();
        forget(&mut self.copy);
        let theirs = self.world.net.lock().unwrap();
        *self.copy.net.lock().unwrap() = Net { plc: theirs.plc.clone(), pages: theirs.pages.clone(), ..Net::default() };
    }

    /// Whoever has brought a DID tells the directory that it lives here now, or still.
    fn settle(&self, action: &Action) {
        let Action::SignUp { did: Some(did), .. } = action else { return };
        let Some(number) = self.world.server.store.account(did) else { return };
        let secret = row(&self.world, number, b"k/sign").unwrap();
        let key = SecretKey::from_bytes(Curve::K256, secret[1..].try_into().unwrap()).unwrap().public().to_did_key();
        let account = Account::read(&row(&self.world, number, b"a/").unwrap()).unwrap();
        lives(&self.world, did, &account.handle, &key, "https://pds.test");
    }

    /// What nobody asks for: time, warnings and a new process.
    fn time_goes_by(&mut self, action: &Action) -> Result<(), String> {
        let since = Since::now(&self.world);
        self.story.push(self.known.words(&self.models[0], action));
        match action {
            Action::Minutes(minutes) => pass(&self.world, *minutes),
            Action::Restart => forget(&mut self.world),
            _ => drop(sweep_warnings(&self.world.server, now_ms(), &|question| crate::accounts::steps::answer(&self.world, &question))),
        }
        let mails = self.known.mails(&self.world, &since);
        self.go_on(action, &nothing(), &mails, &since)
    }

    fn alone(&mut self, action: &Action, network: &str) -> Result<(), String> {
        let Some(request) = self.known.request(&self.world, &self.models[0], action) else { unreachable!() };
        let since = Since::now(&self.world);
        let mut ask = request.ask;
        ask.ip = network.into();
        self.story.push(self.known.words(&self.models[0], action));
        let seen = self.known.see(action, &request.more, Run::new(&ask, request.route).finish(&self.world));
        self.settle(action);
        hear(action, &seen, "");
        let mails = self.known.mails(&self.world, &since);
        self.go_on(action, &seen, &mails, &since)
    }

    fn step(&mut self, step: &Step) -> Result<(), String> {
        // At least two are here.
        let mut step = *step;
        if self.models[0].people.len() < 2 {
            step[0] = 0;
        }
        let Some(first) = self.known.choose(&self.models[0], &step[..6]).filter(|action| self.models.iter().all(|model| is_clear(model, action))) else { return Ok(()) };
        // Ten wrong ones end a code, and an hour does though a mail follows on each other. The last time may meet somebody else.
        if comes_with(&first).is_some_and(|(code, _)| code == GUESS) {
            for _ in 0..9 {
                self.alone(&first, NETWORKS[0])?;
            }
        } else if WHAT[kind_of(step[0])].1 == "ask on" {
            for _ in 0..4 {
                self.alone(&first, NETWORKS[0])?;
                self.time_goes_by(&Action::Minutes(14))?;
            }
        }
        let since = Since::now(&self.world);
        let Some(request) = self.known.request(&self.world, &self.models[0], &first) else { return self.time_goes_by(&first) };
        let second = (step[6] % 2 == 0).then(|| self.known.choose_too(&self.models[0], &first, &step[7..13], step[6] / 2)).flatten();
        let is_clear_too = |second: &Action| {
            let after = |model: &Model, action: &Action| {
                let mut model = model.clone();
                model.act(action, &mut Got::nothing_yet());
                model
            };
            self.models.iter().all(|model| is_clear(model, second) && is_clear(&after(model, second), &first) && is_clear(&after(model, &first), second))
        };
        let second = second.filter(is_clear_too).and_then(|action| Some((self.known.request(&self.world, &self.models[0], &action)?, action)));
        let network = NETWORKS[step[13] as usize % NETWORKS.len()];
        let Some((other, second)) = second else { return self.alone(&first, network) };
        let mut ask = request.ask;
        ask.ip = network.into();
        let run = Run::new(&ask, request.route);
        self.story.push(format!("at once: {}, and {}", self.known.words(&self.models[0], &first), self.known.words(&self.models[0], &second)));
        let mut ask = other.ask;
        ask.ip = NETWORKS[step[13] as usize / 3 % NETWORKS.len()].into();
        // Whoever brings a DID whose account ends just now has told the directory before.
        if let (Action::SignUp { did: Some(new), .. }, Action::Delete { did } | Action::End { did, .. }) | (Action::Delete { did } | Action::End { did, .. }, Action::SignUp { did: Some(new), .. }) = (&first, &second)
            && new == did
        {
            leaves(&self.world);
        }
        let order: Vec<u32> = (0..16).map(|turn| (step[13] as u32 * 40503 + turn * 30011) >> 3).collect();
        let [one, two] = both(&self.world, run, Run::new(&ask, other.route), &order);
        let [one, two] = [(&first, &request.more, one), (&second, &other.more, two)].map(|(action, more, (reply, mails))| Seen { mails_before: mails - since.mails, ..self.known.see(action, more, reply) });
        hear(&first, &one, " at once");
        hear(&second, &two, " at once");
        self.settle(&first);
        self.settle(&second);
        let mails = self.known.mails(&self.world, &since);
        self.story.push(format!("  they hear {} {} and {} {}, and there are {mails:?}", one.status, one.name, two.status, two.name));
        let events = events_since(&self.world, since.events);
        let (mut found, mut wrong) = (Vec::new(), String::new());
        for model in &self.models {
            match fits_both(model, (&first, &one), (&second, &two), &mails, &events) {
                Ok(models) => found.extend(models),
                Err(why) => wrong = why,
            }
        }
        if found.is_empty() {
            return Err(wrong);
        }
        self.models = found;
        self.has_its_handle(&[(&first, &one), (&second, &two)])
    }

    /// Whoever has just got another handle has it in the directory too.
    fn has_its_handle(&mut self, done: &[(&Action, &Seen)]) -> Result<(), String> {
        let of_handles: Vec<&(&Action, &Seen)> = done.iter().filter(|one| matches!(one.0, Action::Rename { .. } | Action::SetHandle { .. })).collect();
        // One that was refused may have told the directory all the same, if we didn't hear that it did.
        if of_handles.is_empty() || of_handles.iter().any(|one| one.1.status != 200) {
            return Ok(());
        }
        let net = self.world.net.lock().unwrap();
        let named = |did: &str| match net.plc.get(did).and_then(|all| all.last()).and_then(|last| last.get("alsoKnownAs")) {
            Some(Json::Array(names)) => names.first().map(|name| if let Json::Text(name) = name { name.clone() } else { String::new() }),
            _ => None,
        };
        for (action, _) in of_handles {
            let Some(did) = account_of(&self.models[0], action) else { continue };
            let is_so = |model: &Model| model.people.get(&did).is_none_or(|person| named(&did) == Some(format!("at://{}", person.handle)));
            if !self.models.iter().any(is_so) {
                return Err(format!("{action:?}: the directory has the handle {:?}", named(&did)));
            }
            self.models.retain(is_so);
        }
        Ok(())
    }

    fn go_on(&mut self, action: &Action, seen: &Seen, mails: &[Mail], since: &Since) -> Result<(), String> {
        if seen.status != 200 {
            self.story.push(format!("  they hear {} {}", seen.status, seen.name));
        }
        let events = events_since(&self.world, since.events);
        let (mut found, mut wrong) = (Vec::new(), String::new());
        for model in &self.models {
            match fits(model, &[(action, seen)], mails, &events) {
                Ok(model) => found.push(model),
                Err(why) => wrong = why,
            }
        }
        if found.is_empty() {
            return Err(wrong);
        }
        self.models = found;
        self.has_its_handle(&[(action, seen)])
    }

    /// Tries everything that there is. Nothing of it happens to the world itself.
    fn try_all(&mut self, step: usize) -> Result<(), String> {
        let mut tries: Vec<Action> = Vec::new();
        for model in &self.models {
            for action in self.known.tries(model).into_iter().chain(names(model, step)) {
                if !tries.contains(&action) {
                    tries.push(action);
                }
            }
        }
        let mark = self.known.secrets.len();
        let mut is_new = true;
        for action in tries {
            let models: Vec<Model> = self.models.iter().map(Model::restarted).collect();
            if !models.iter().all(|model| is_clear(model, &action)) {
                continue;
            }
            if is_new {
                self.renew_copy();
            }
            let Some(request) = self.known.request(&self.copy, &models[0], &action) else { unreachable!() };
            let (since, submits) = (Since::now(&self.copy), self.copy.server.store.standin_submits());
            let answer = Run::new(&request.ask, request.route).finish(&self.copy);
            let seen = self.known.see(&action, &request.more, answer);
            let (mails, events) = (self.known.mails(&self.copy, &since), events_since(&self.copy, since.events));
            let mut left = Vec::new();
            let mut wrong = String::new();
            is_new = false;
            for (model, before) in models.iter().zip(std::mem::take(&mut self.models)) {
                match fits(model, &[(&action, &seen)], &mails, &events) {
                    Ok(after) => {
                        is_new |= after != *model;
                        left.push(before);
                    }
                    Err(why) => wrong = why,
                }
            }
            if left.is_empty() {
                return Err(format!("afterwards, {wrong}. ({})", self.known.words(&models[0], &action)));
            }
            self.models = left;
            if !is_new && seen.status >= 400 && self.copy.server.store.standin_submits() != submits {
                return Err(format!("afterwards, {action:?} is refused and writes something all the same"));
            }
            self.known.ids.retain(|_, id| *id < mark);
            self.known.secrets.truncate(mark);
        }
        Ok(())
    }
}

impl Known {
    /// For people.
    fn words(&self, model: &Model, action: &Action) -> String {
        let mut words = format!("{action:?}");
        for (did, person) in &model.people {
            words = words.replace(did.as_str(), &format!("{} ({})", did, person.handle));
        }
        words
    }
}

// ---- Many

/// Splitmix64
fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut mixed = *state;
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

/// Each sequence does only half of all that there is, with what that needs, and so much the more often. What takes five steps of a few kinds would hardly ever come otherwise.
fn steps_of(seed: u64, length: usize) -> Vec<Step> {
    let mut state = seed;
    let mut is_in = WHAT.map(|what| ["sign up", "sign in"].contains(&what.1) || random(&mut state) % 2 == 0);
    for (what, needs) in NEEDS {
        if is_in[place_of(what)] {
            needs.iter().for_each(|need| is_in[place_of(need)] = true);
        }
    }
    let mut number = || (random(&mut state) % 10_000) as u16;
    let mut steps = Vec::new();
    for _ in 0..length {
        let mut step: Step = std::array::from_fn(|_| number());
        for place in [0, 7] {
            while !is_in[kind_of(step[place])] {
                step[place] = number();
            }
        }
        // What two change at once is most of the time the same.
        let first = WHAT[kind_of(step[0])].1;
        let both: Vec<&[&str]> = TOGETHER.into_iter().filter(|all| all.contains(&first)).collect();
        if !both.is_empty() && number() % 3 > 0 {
            let all = both[number() as usize % both.len()];
            while !is_in[kind_of(step[7])] || !all.contains(&WHAT[kind_of(step[7])].1) {
                step[7] = number();
            }
        }
        steps.push(step);
    }
    steps
}

/// How far it got, and what is wrong then, with all that was done.
struct Failure {
    at: usize,
    why: String,
    story: Vec<String>,
}

/// All that was done, if it fits.
fn play(steps: &[Step]) -> Result<Vec<String>, Failure> {
    let mut play = Play::new();
    for (at, step) in steps.iter().enumerate() {
        let done = catch_unwind(AssertUnwindSafe(|| play.step(step).and_then(|()| play.try_all(at))));
        let why = match done {
            Ok(Ok(())) => continue,
            Ok(Err(why)) => why,
            Err(panic) => panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string())).unwrap_or("a panic".into()),
        };
        return Err(Failure { at, why, story: play.story });
    }
    Ok(play.story)
}

/// Leaves out whatever isn't needed for it to fail.
fn shorter(steps: &[Step], failure: Failure) -> (Vec<Step>, Failure) {
    let mut best = steps[..=failure.at].to_vec();
    let mut last = failure;
    let mut size = best.len() / 2;
    while size > 0 {
        let mut at = 0;
        while at < best.len() {
            let mut fewer = best.clone();
            fewer.drain(at..(at + size).min(best.len()));
            match play(&fewer) {
                Err(failure) => {
                    fewer.truncate(failure.at + 1);
                    (best, last) = (fewer, failure);
                }
                Ok(_) => at += size,
            }
        }
        size /= 2;
    }
    // And two at once only where that matters
    for at in 0..best.len() {
        let mut single = best.clone();
        if at < single.len() && single[at][6] % 2 == 0 {
            single[at][6] = 1;
            if let Err(failure) = play(&single) {
                single.truncate(failure.at + 1);
                (best, last) = (single, failure);
            }
        }
    }
    (best, last)
}

/// What is wrong, if anything is, with as few steps as show it.
fn check(seed: u64, length: usize) -> Result<Vec<String>, String> {
    let steps = steps_of(seed, length);
    play(&steps).map_err(|failure| {
        let (steps, failure) = shorter(&steps, failure);
        format!("seed {seed}, {} steps: {}\n\n{}\n\n{steps:?}\n", steps.len(), failure.why, failure.story.join("\n"))
    })
}

fn all_of(seeds: std::ops::Range<u64>) {
    for seed in seeds {
        if let Err(why) = check(seed, 40) {
            panic!("{why}");
        }
    }
}

#[test]
fn in_any_order() {
    all_of(0..16);
}

#[test]
fn in_any_order_by_other_seeds() {
    all_of(16..32);
}

#[test]
fn in_any_order_by_still_others() {
    all_of(32..48);
}

#[test]
fn in_any_order_by_the_last_seeds() {
    all_of(48..64);
}

/// Otherwise nobody could look at one that failed again. Accounts have another DID each time, and so have codes.
#[test]
fn a_seed_means_the_same_each_time() {
    let without_dids = |story: Vec<String>| -> Vec<String> {
        story.into_iter().map(|line| line.split("did:plc:").enumerate().map(|(at, part)| if at == 0 { part } else { &part[24..] }).collect()).collect()
    };
    for seed in 0..4 {
        let [first, second] = [0, 1].map(|_| without_dids(check(seed, 60).unwrap()));
        assert_eq!(first, second);
    }
}

/// `SEQUENCES=100..200 LENGTH=60`, by hand and under tools/limited, on four threads. With `FIRST=1` it ends at the first that fails, and with `HEARD=1` it says how often each step came to what.
#[test]
#[ignore]
fn many_in_any_order() {
    let set = |name: &str| std::env::var(name).ok();
    let (from, to) = set("SEQUENCES").and_then(|range| range.split_once("..").map(|(from, to)| (from.parse().unwrap(), to.parse().unwrap()))).unwrap_or((0, 100));
    let length = set("LENGTH").map_or(40, |length| length.parse().unwrap());
    let is_first_enough = set("FIRST").is_some();
    let start = std::time::Instant::now();
    // Each that fails is run many times, and each time it says so.
    std::panic::set_hook(Box::new(|_| ()));
    let (next, failed) = (AtomicU64::new(from), Mutex::new(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !is_first_enough || failed.lock().unwrap().is_empty() {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= to {
                        break;
                    }
                    if let Err(why) = check(seed, length) {
                        failed.lock().unwrap().insert(seed, why);
                    }
                }
            });
        }
    });
    drop(std::panic::take_hook());
    let (done, failed) = (next.into_inner().min(to) - from, failed.into_inner().unwrap());
    println!("{done} sequences of {length} steps in {:?}, and {} fail\n\n{}", start.elapsed(), failed.len(), failed.values().cloned().collect::<Vec<_>>().join("\n"));
    if set("HEARD").is_some() {
        HEARD.lock().unwrap().iter().for_each(|(what, count)| println!("{count:8} {what}"));
    }
    assert!(failed.is_empty());
}
