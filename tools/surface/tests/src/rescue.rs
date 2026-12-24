//! What owners need to get their account back from somebody who has a session of it, or a password that isn't theirs any more. Nothing that such a one
//! does may use it up. From enough addresses only the limits of the account itself are left, and those are what this is about. What a thief can do
//! to codes and mails is in accounts/stolen.rs.

use crate::accounts::mails::{confirm, mails, request_reset, reset, rest, someone, token, update};
use crate::accounts::sessions::{app_password, go, refresh, sign_in};
use crate::accounts::steps::{change, put, row, rows, text};
use crate::moving::{CAR, IMPORT};
use crate::oauth::list;
use crate::oauth::methods::{ALL, allowed_by, by_with};
use crate::oauth::pushes::{APP, nonce, publish};
use crate::oauth::tokens::{Caller, Login};
use crate::records::{NOTE, create};
use crate::world::{Ask, Reply, World};
use crate::yubikeys;
use server::{APART, Auth, Mailed, OAUTH, ROUTES, Route, Verb};
use std::cell::Cell;
use std::collections::BTreeSet;

/// To sign in, to stay so, a new password, and to end sessions and what programs have; and then to undo what else a thief can do to an account, or to
/// leave with it.
const NEEDED: [&str; 17] = [
    list::PATH,
    AUTHORIZE,
    REVOKE,
    TOKEN,
    "com.atproto.identity.requestPlcOperationSignature",
    "com.atproto.identity.updateHandle",
    ACTIVATE,
    "com.atproto.server.createAppPassword",
    "com.atproto.server.createSession",
    "com.atproto.server.deleteSession",
    "com.atproto.server.refreshSession",
    "com.atproto.server.requestAccountDelete",
    "com.atproto.server.requestEmailUpdate",
    "com.atproto.server.requestPasswordReset",
    "com.atproto.server.resetPassword",
    "com.atproto.server.revokeAppPassword",
    "com.atproto.server.updateEmail",
];

const AUTHORIZE: &str = "/oauth/authorize";
const REVOKE: &str = "/oauth/revoke";
const TOKEN: &str = "/oauth/token";
const ACTIVATE: &str = "com.atproto.server.activateAccount";
const DEACTIVATE: &str = "com.atproto.server.deactivateAccount";
const EMAIL: &str = "alice@example.com";
const WRONG: &str = "AAAAA-AAAAA";
const APP_PASSWORD: &str = "aaaa-bbbb-cccc-dddd";

/// What somebody has who isn't the owner.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Loot {
    Nothing,
    /// A session that began with the owner's password.
    Session,
    /// The owner's password, until there is a new one.
    Password,
    AppPassword,
    /// The tokens of apps that the owner has let in. One of them may do all that an app can be allowed.
    App,
}

/// As if so much time had passed since the last mails.
fn two_minutes_pass(world: &World, did: &str) {
    let number = world.server.store.account(did).unwrap();
    let codes = rows(world, number, "m/").into_iter().map(|(key, value)| {
        let mut mailed = Mailed::read(&value).unwrap();
        mailed.created -= 2 * 60 * 1000;
        (key.into_bytes(), Some(mailed.write()))
    });
    put(world, number, codes.collect());
    rest(world);
}

struct Thief<'a> {
    world: &'a World,
    loot: Loot,
    did: String,
    nonce: String,
    /// The first of its sessions.
    access: String,
    /// What it has in place of one, if it is an app: a token for all that apps can be allowed.
    token: Option<String>,
    /// The refresh tokens of all of them.
    sessions: Vec<String>,
    /// What apps can have tokens for, and the refresh tokens of those that have them.
    logins: Vec<Login>,
    apps: Vec<String>,
    /// It never asks twice from the same address.
    asked: usize,
    /// The methods of which it got less than it asked for.
    over: BTreeSet<&'static str>,
    /// It has put up all that may wait for a record.
    is_full: bool,
}

impl Thief<'_> {
    fn password(&self) -> &'static str {
        match self.loot {
            Loot::Nothing | Loot::Session | Loot::App => "a guess",
            Loot::Password => "alice-pass",
            Loot::AppPassword => APP_PASSWORD,
        }
    }

    fn address(&mut self) -> String {
        self.asked += 1;
        format!("2001:db8:{:x}:{:x}::1", self.asked >> 16, self.asked & 0xffff)
    }

    /// The request as it has to send it, from another address each time.
    fn made(&mut self, mut ask: Ask) -> Ask {
        let session = ("Authorization".to_string(), format!("Bearer {}", self.access));
        if let Some(token) = &self.token
            && ask.headers.contains(&session)
        {
            ask.headers.retain(|header| *header != session);
            ask = by_with(&self.nonce, &ask, token);
        }
        ask.ip = self.address();
        ask
    }

    fn go(&mut self, ask: Ask) -> Reply {
        let ask = self.made(ask);
        let reply = go(self.world, &ask);
        self.saw(&ask.nsid, &reply);
        reply
    }

    fn saw(&mut self, name: &str, reply: &Reply) {
        if reply.status == 429 {
            self.over.insert(ROUTES.iter().chain(&OAUTH).find(|route| route.nsid == name).unwrap().nsid);
        }
    }

    fn app(&mut self) -> Caller<'_> {
        Caller { world: self.world, ip: self.address(), nonce: &self.nonce }
    }

    /// So often, or until there is an end to it.
    fn repeat(&mut self, most: usize, one: impl Fn(&mut Self, usize) -> Reply) -> Vec<Reply> {
        let mut replies = Vec::new();
        for number in 0..most {
            replies.push(one(self, number));
            if replies.len() > 3 && replies[replies.len() - 3..].iter().all(|reply| reply.status == 429) {
                break;
            }
        }
        replies
    }

    /// Does all that it can with this method.
    fn attack(&mut self, route: &Route) {
        let (name, world, did) = (route.nsid, self.world, self.did.clone());
        let password = self.password();
        let post = |thief: &mut Self, body: &str| thief.go(Ask::post(name, body).bearer(&thief.access));
        let poke = |thief: &mut Self| thief.go(Ask::poke(name).bearer(&thief.access));
        match name {
            _ if matches!(route.auth, Auth::Admin | Auth::Moderator) => assert_eq!(post(self, "{}").status, 401),
            // These only pass something on.
            // This server has no YubiKeys. A thief who has the password of an account without one could register their own, and then the operator has to remove it (SURFACE.md, "YubiKeys").
            yubikeys::PATH | yubikeys::ADD | yubikeys::REMOVE => {}
            "app.bsky.notification.registerPush" | "app.bsky.notification.unregisterPush" | "com.atproto.moderation.createReport" => {}
            "com.atproto.server.createSession" => {
                let replies = self.repeat(700, |thief, _| thief.go(sign_in(&did, password)));
                self.sessions.extend(replies.iter().filter(|reply| reply.status == 200).map(|reply| reply.at("refreshJwt")));
            }
            "com.atproto.server.refreshSession" => {
                // More of them than it takes until all together have no more
                for number in (0..self.sessions.len()).rev().take(5) {
                    for _ in 0..1000 {
                        let reply = self.go(refresh(&self.sessions[number]));
                        if reply.status != 200 {
                            break;
                        }
                        self.sessions[number] = reply.at("refreshJwt");
                    }
                }
            }
            "com.atproto.server.deleteSession" => {
                // It keeps one, or it couldn't go on.
                while self.sessions.len() > 1 {
                    let token = self.sessions.pop().unwrap();
                    self.go(Ask::poke(name).bearer(&token));
                }
            }
            "/oauth/par" => {
                for _ in 0..60 {
                    assert_ne!(self.app().lets_in(&did, "a guess", "").0.status, 303);
                }
            }
            TOKEN => {
                for _ in 0..5 {
                    let login = self.app().lets_in(&did, password, "").1;
                    self.logins.extend(login);
                }
                for login in std::mem::take(&mut self.logins) {
                    let reply = self.app().begins(&login);
                    if reply.status == 200 {
                        self.apps.push(reply.at("refresh_token"));
                    }
                    self.saw(name, &reply);
                }
                for number in (0..self.apps.len()).rev().take(5) {
                    for _ in 0..500 {
                        let token = self.apps[number].clone();
                        let reply = self.app().renews(&token);
                        self.saw(name, &reply);
                        if reply.status != 200 {
                            break;
                        }
                        self.apps[number] = reply.at("refresh_token");
                    }
                }
            }
            REVOKE => {
                // It keeps one, or it couldn't go on.
                while self.apps.len() > 1 {
                    let token = self.apps.pop().unwrap();
                    self.app().gives_back(&token);
                }
            }
            AUTHORIZE => {
                self.repeat(700, |thief, _| {
                    let (reply, login) = thief.app().lets_in(&did, password, "");
                    thief.logins.extend(login);
                    thief.saw(name, &reply);
                    reply
                });
            }
            list::PATH => drop(self.repeat(700, |thief, _| {
                let ip = thief.address();
                let reply = list::seen_from(world, &ip, &did, password, "");
                thief.saw(name, &reply);
                reply
            })),
            list::END => {
                let ip = self.address();
                let mut page = list::seen_from(world, &ip, &did, password, "");
                for _ in 0..500 {
                    if page.status != 200 || page.text().contains("name=\"password\"") {
                        break;
                    }
                    let ip = self.address();
                    let Some(next) = list::end_from(world, &ip, &page) else { break };
                    self.saw(name, &next);
                    page = next;
                }
            }
            "com.atproto.identity.requestPlcOperationSignature"
            | "com.atproto.server.requestAccountDelete"
            | "com.atproto.server.requestEmailConfirmation"
            | "com.atproto.server.requestEmailUpdate" => {
                for _ in 0..30 {
                    two_minutes_pass(world, &did);
                    poke(self);
                }
            }
            "com.atproto.server.requestPasswordReset" => {
                // One in two minutes, for an hour
                for _ in 0..30 {
                    two_minutes_pass(world, &did);
                    self.repeat(5, |thief, _| thief.go(request_reset(EMAIL)));
                }
            }
            "com.atproto.server.resetPassword" => drop(self.repeat(200, |thief, _| thief.go(reset(WRONG, "mallorys-pass")))),
            "com.atproto.server.confirmEmail" => drop(self.repeat(200, |thief, _| thief.go(confirm(&thief.access, EMAIL, WRONG)))),
            "com.atproto.server.updateEmail" => {
                let more = [token(WRONG), r#","emailAuthFactor":false"#.into(), r#","emailAuthFactor":true"#.into(), String::new()];
                for email in [EMAIL, "mallory@example.com"] {
                    self.repeat(400, |thief, number| thief.go(update(&thief.access, email, &more[number % 4])));
                }
            }
            "com.atproto.server.deleteAccount" => {
                let body = format!(r#"{{"did":"{did}","password":"{password}","token":"{WRONG}"}}"#);
                self.repeat(200, |thief, _| post(thief, &body));
            }
            "com.atproto.identity.signPlcOperation" => drop(self.repeat(200, |thief, _| post(thief, &format!(r#"{{"token":"{WRONG}"}}"#)))),
            "com.atproto.identity.submitPlcOperation" => drop(self.repeat(20, |thief, _| post(thief, r#"{"operation":{}}"#))),
            "com.atproto.identity.refreshIdentity" => drop(self.repeat(200, |thief, _| post(thief, &format!(r#"{{"identifier":"{did}"}}"#)))),
            "com.atproto.identity.updateHandle" => {
                self.repeat(200, |thief, number| post(thief, &format!(r#"{{"handle":"mallory{}.pds.test"}}"#, number % 2)));
            }
            ACTIVATE | DEACTIVATE => {
                // It ends with an account that isn't active.
                self.repeat(600, |thief, number| {
                    let ask = if number % 2 == 0 { Ask::poke(ACTIVATE) } else { Ask::post(DEACTIVATE, "{}") };
                    thief.go(ask.bearer(&thief.access))
                });
            }
            "com.atproto.server.createAccount" => {
                let body = format!(r#"{{"handle":"alice.pds.test","email":"{EMAIL}","password":"mallorys-pass"}}"#);
                self.repeat(20, |thief, _| thief.go(Ask::post(name, &body)));
            }
            // An app password will do for that.
            "at.hailey.cocoon.createAgent" => drop(self.repeat(200, |thief, _| post(thief, "{}"))),
            "com.atproto.server.createAppPassword" => drop(self.repeat(200, |thief, number| post(thief, &format!(r#"{{"name":"app {number}"}}"#)))),
            "com.atproto.server.revokeAppPassword" => {
                self.repeat(400, |thief, number| post(thief, &format!(r#"{{"name":"app {}"}}"#, number / 2)));
            }
            "com.atproto.server.reserveKemKey" | "com.atproto.server.reserveSigningKey" => drop(self.repeat(100, |thief, _| post(thief, "{}"))),
            "com.atproto.repo.applyWrites" => {
                let writes = vec![create(NOTE, "a", "{}"); 800].join(",");
                self.repeat(6, |thief, _| post(thief, &format!(r#"{{"repo":"{did}","writes":[{writes}]}}"#)));
            }
            "com.atproto.repo.createRecord" | "com.atproto.repo.putRecord" | "com.atproto.repo.deleteRecord" => {
                let record = if name.ends_with("deleteRecord") { "" } else { r#","record":{},"validate":false"# };
                self.repeat(100, |thief, number| {
                    post(thief, &format!(r#"{{"repo":"{did}","collection":"{NOTE}","rkey":"a{}"{record}}}"#, number / 2))
                });
            }
            // What anybody may send, with a token of their own if they have one. A thief has none.
            "com.atproto.space.authorizeSpaceSync" | "com.atproto.space.notifyRepoUpdate" | "com.atproto.space.notifyCredentialsRevoked" => drop(self.repeat(100, |thief, _| post(thief, "{}"))),
            _ if name.starts_with("com.atproto.space.") || name.starts_with("com.atproto.memberspace.") => {
                // One of the account's own, which is there if the thief may make one.
                let space = format!("at:space/{did}/com.example.forum/thiefs");
                self.go(Ask::post("com.atproto.space.createSpace", r#"{"spaceType":"com.example.forum","skey":"thiefs","policy":{"$type":"com.atproto.memberspace.policy"}}"#).bearer(&self.access));
                let many = |one: &dyn Fn(usize) -> String| (0..100).map(one).collect::<Vec<_>>().join(",");
                let rest = match name.rsplit('.').next().unwrap() {
                    "putMembers" => format!(r#","members":[{}]"#, many(&|n| format!(r#"{{"did":"did:web:m{n}.zz","read":true,"write":true}}"#))),
                    "removeMembers" => format!(r#","dids":[{}]"#, many(&|n| format!(r#""did:web:m{n}.zz""#))),
                    "applyWrites" => format!(r#","repo":"{did}","writes":[{}]"#, many(&|_| format!(r#"{{"$type":"{name}#create","collection":"{NOTE}","value":{{}}}}"#))),
                    "deleteRecord" => format!(r#","repo":"{did}","collection":"{NOTE}","rkey":"a""#),
                    "createSpace" => r#","spaceType":"com.example.forum""#.to_string(),
                    _ => format!(r#","repo":"{did}","collection":"{NOTE}","rkey":"a","record":{{}}"#),
                };
                self.repeat(100, |thief, _| post(thief, &format!(r#"{{"space":"{space}","policy":{{"$type":"com.atproto.personalspace.policy"}}{rest}}}"#)));
            }
            "com.atproto.repo.uploadBlob" => {
                // Files as large as they can be, and more than may wait for a record.
                let replies = self.repeat(25, |thief, number| {
                    let ask = thief.made(Ask::upload(name, "a/b", &vec![number as u8; 100_000]).bearer(&thief.access));
                    world.ask(&ask)
                });
                let uploads = replies.iter().filter(|reply| reply.status == 200).count();
                assert!(uploads == 0 || uploads == 20 && replies[24].at("error") == "TooManyBlobs", "{uploads}");
                self.is_full |= uploads > 0;
            }
            IMPORT => drop(self.repeat(30, |thief, _| thief.go(Ask::upload(name, CAR, b"not a file").bearer(&thief.access)))),
            "app.bsky.actor.putPreferences" => drop(self.repeat(100, |thief, _| post(thief, r#"{"preferences":[]}"#))),
            // An account that is in use has none, and one that isn't is kept from nothing by it.
            "at.hailey.diamondback.startPull" | "at.hailey.diamondback.stopPull" => drop(self.repeat(100, |thief, _| poke(thief))),
            _ => panic!("say here what a thief would do with {name}"),
        }
    }
}

struct Owner<'a> {
    world: &'a World,
    did: String,
    nonce: String,
    password: String,
    used: BTreeSet<String>,
    count: usize,
}

impl Owner<'_> {
    #[track_caller]
    fn go(&mut self, ask: Ask) -> Reply {
        let reply = go(self.world, &ask);
        assert_eq!(reply.status, 200, "{}: {}", ask.nsid, reply.text());
        self.used.insert(ask.nsid);
        reply
    }

    /// What is in the last mail of this kind, whoever asked for that.
    fn code(&self, what: &str) -> String {
        let net = self.world.net.lock().unwrap();
        let codes = net.mails.iter().filter_map(|mail| text(mail, "subject").split_once(&format!("{what} code is ")).map(|parts| parts.1.to_string()));
        codes.last().expect("no such mail")
    }

    /// Signs in here or there, with a code if the account wants one. Whoever has a session can make it want that.
    #[track_caller]
    fn enters(&mut self, name: &str, enter: impl Fn(&Self, &str) -> Reply) -> Reply {
        two_minutes_pass(self.world, &self.did);
        self.used.insert(name.to_string());
        let reply = enter(self, "");
        let wants_code = reply.status == 401 && reply.at("error") == "AuthFactorTokenRequired" || reply.status == 200 && reply.text().contains("name=\"code\"");
        if wants_code { enter(self, &self.code("sign-in")) } else { reply }
    }

    #[track_caller]
    fn signs_in(&mut self) -> Reply {
        self.enters("com.atproto.server.createSession", |owner, code| {
            let body = format!(r#"{{"identifier":"{}","password":"{}","authFactorToken":"{code}"}}"#, owner.did, owner.password);
            go(owner.world, &Ask::post("com.atproto.server.createSession", &body))
        })
        .ok()
    }

    /// Whatever the password is enough for.
    #[track_caller]
    fn gets_in(&mut self) {
        let mut session = self.signs_in();
        for _ in 0..3 {
            session = self.go(refresh(&session.at("refreshJwt")));
        }
        self.count += 1;
        let name = format!("one more {}", self.count);
        let (key, number) = (format!("w/{name}"), self.world.server.store.account(&self.did).unwrap());
        app_password(self.world, &self.did, &name, "dddd-bbbb-cccc-dddd", false);
        self.go(Ask::post("com.atproto.server.revokeAppPassword", &format!(r#"{{"name":"{name}"}}"#)).bearer(&session.at("accessJwt")));
        assert!(row(self.world, number, key.as_bytes()).is_none());

        let nonce = self.nonce.clone();
        let app = Caller { world: self.world, ip: "192.0.2.1".into(), nonce: &nonce };
        let login = Cell::new(None);
        let reply = self.enters(AUTHORIZE, |owner, code| {
            let (reply, found) = app.lets_in(&owner.did, &owner.password, code);
            login.set(found);
            reply
        });
        let login = login.take().unwrap_or_else(|| panic!("{}", reply.text()));
        let mut token = app.begins(&login).ok().at("refresh_token");
        for _ in 0..3 {
            token = app.renews(&token).ok().at("refresh_token");
        }
        app.gives_back(&token).ok();
        assert_eq!(app.renews(&token).status, 400);
        // One more, which they find on their list and end there. From another address, as this one has signed in often enough for these minutes.
        let app = Caller { ip: "192.0.2.2".into(), ..app };
        let login = Cell::new(None);
        self.enters(AUTHORIZE, |owner, code| {
            let (reply, found) = app.lets_in(&owner.did, &owner.password, code);
            login.set(found);
            reply
        });
        let token = app.begins(&login.take().unwrap()).ok().at("refresh_token");
        let page = self.enters(list::PATH, |owner, code| list::seen_from(owner.world, "192.0.2.2", &owner.did, &owner.password, code));
        assert_eq!(list::end_from(self.world, "192.0.2.2", &page).expect("an empty list").status, 200);
        assert_eq!(app.renews(&token).status, 400);
        self.used.extend([TOKEN.to_string(), REVOKE.to_string()]);

        let other = self.signs_in();
        for token in [other.at("refreshJwt"), session.at("refreshJwt")] {
            self.go(Ask::poke("com.atproto.server.deleteSession").bearer(&token));
            assert_eq!(go(self.world, &refresh(&token)).status, 400);
        }
    }

    #[track_caller]
    fn takes_a_new_password(&mut self) {
        // If a thief has asked for a mail a moment ago, there is none now, but that one was for the owner too.
        self.go(request_reset(EMAIL));
        self.count += 1;
        self.password = format!("owners-pass-{}", self.count);
        self.go(reset(&self.code("password reset"), &self.password));
    }

    /// What a session is enough to change.
    #[track_caller]
    fn undoes_the_rest(&mut self) {
        let token = self.signs_in().at("accessJwt");
        self.go(Ask::poke(ACTIVATE).bearer(&token));
        // It costs points like a record, so it needs none of its own.
        let picture = Ask::upload("com.atproto.repo.uploadBlob", "a/b", &vec![b'!'; 100_000]).bearer(&token);
        self.world.ask(&picture).ok();
        self.count += 1;
        let handle = format!(r#"{{"handle":"alice{}.pds.test"}}"#, self.count);
        self.go(Ask::post("com.atproto.identity.updateHandle", &handle).bearer(&token));
        assert_eq!(self.signs_in().at("active"), "true");
        self.go(Ask::post("com.atproto.server.createAppPassword", r#"{"name":"instead of the phone"}"#).bearer(&token));
        two_minutes_pass(self.world, &self.did);
        for method in ["identity.requestPlcOperationSignature", "server.requestAccountDelete", "server.requestEmailUpdate"] {
            let before = mails(self.world);
            self.go(Ask::poke(&format!("com.atproto.{method}")).bearer(&token));
            assert_eq!(mails(self.world), before + 1);
        }
        let code = self.code("email update");
        self.go(update(&token, EMAIL, &format!(r#","token":"{code}","emailAuthFactor":false"#)));
    }
}

/// The thief comes before and after each thing that the owner does. Gives back the methods of which it had no more at first.
fn meet(loot: Loot, is_reversed: bool) -> BTreeSet<&'static str> {
    let mut world = World::with(|config| (config.has_oauth, config.has_rate_limits, config.has_pulls) = (true, true, true));
    publish(&world, APP);
    let (made, did, _) = someone(&world, "alice");
    world.trust(&[&did]);
    // Or whoever has a session could give the account another address, which has rules of its own (accounts/warnings.rs).
    change(&world, &did, |account| account.confirmed = Some(1));
    app_password(&world, &did, "phone", APP_PASSWORD, true);
    let first = match loot {
        Loot::Nothing | Loot::App => None,
        Loot::Session => Some(made),
        Loot::Password => Some(go(&world, &sign_in(&did, "alice-pass")).ok()),
        Loot::AppPassword => Some(go(&world, &sign_in(&did, APP_PASSWORD)).ok()),
    };
    let access = first.as_ref().map_or("none".into(), |first| first.at("accessJwt"));
    let sessions = first.iter().map(|first| first.at("refreshJwt")).collect();
    let nonce = nonce(&world);
    let mut owner = Owner { world: &world, did: did.clone(), nonce: nonce.clone(), password: "alice-pass".into(), used: BTreeSet::new(), count: 0 };
    let mut thief = Thief { world: &world, loot, did, nonce, access, token: None, sessions, logins: Vec::new(), apps: Vec::new(), asked: 0, over: BTreeSet::new(), is_full: false };
    if loot == Loot::App {
        let login = thief.app().lets_in(&owner.did, &owner.password, "").1;
        thief.logins.extend(login);
        thief.token = Some(allowed_by(&world, "alice", ALL));
    }

    // What is only read has no limits but those of an address.
    let mut routes: Vec<&Route> = ROUTES.iter().chain(&OAUTH).filter(|route| route.verb != Verb::Get).collect();
    if is_reversed {
        routes.reverse();
    }
    // Whoever has no points left for writing can't do much of the rest.
    routes.sort_by_key(|route| route.nsid == "com.atproto.repo.applyWrites");
    routes.iter().for_each(|route| thief.attack(route));
    let over = std::mem::take(&mut thief.over);
    assert_eq!(thief.is_full, first.is_some() || loot == Loot::App);
    if loot != Loot::Password {
        owner.gets_in();
    }
    owner.takes_a_new_password();
    owner.gets_in();
    // What it had may still be good for something.
    routes.iter().for_each(|route| thief.attack(route));
    owner.gets_in();
    owner.undoes_the_rest();
    routes.iter().for_each(|route| thief.attack(route));
    owner.takes_a_new_password();
    owner.gets_in();
    assert!(owner.used.iter().map(String::as_str).eq(NEEDED), "{:?}", owner.used);
    over
}

/// `gone`: what the owner needs too and the thief can use up, or this would say nothing. The owner's must be others.
#[track_caller]
fn check(loot: Loot, gone: &[&str]) {
    // Some of what it does gets in the way of the rest.
    let over = &meet(loot, false) | &meet(loot, true);
    let both: Vec<&str> = over.into_iter().filter(|name| NEEDED.contains(name)).collect();
    assert_eq!(both, gone);
}

#[test]
fn a_stranger_uses_up_nothing_that_the_owner_needs() {
    check(Loot::Nothing, &[]);
}

#[test]
fn a_stolen_session_uses_up_nothing_that_the_owner_needs() {
    check(
        Loot::Session,
        &[
            "com.atproto.identity.requestPlcOperationSignature",
            "com.atproto.identity.updateHandle",
            ACTIVATE,
            "com.atproto.server.createAppPassword",
            "com.atproto.server.refreshSession",
            "com.atproto.server.requestAccountDelete",
            "com.atproto.server.requestEmailUpdate",
            "com.atproto.server.updateEmail",
        ],
    );
}

#[test]
fn an_old_password_uses_up_nothing_that_the_owner_needs() {
    check(
        Loot::Password,
        &[
            // It writes where somebody has signed in from.
            list::PATH,
            AUTHORIZE,
            TOKEN,
            "com.atproto.identity.requestPlcOperationSignature",
            "com.atproto.identity.updateHandle",
            ACTIVATE,
            "com.atproto.server.createAppPassword",
            "com.atproto.server.createSession",
            "com.atproto.server.refreshSession",
            "com.atproto.server.requestAccountDelete",
            "com.atproto.server.requestEmailUpdate",
            "com.atproto.server.updateEmail",
        ],
    );
}

#[test]
fn an_app_password_uses_up_nothing_that_the_owner_needs() {
    check(Loot::AppPassword, &["com.atproto.identity.updateHandle", "com.atproto.server.createSession", "com.atproto.server.refreshSession"]);
}

#[test]
fn an_app_uses_up_nothing_that_the_owner_needs() {
    check(Loot::App, &[TOKEN, "com.atproto.identity.requestPlcOperationSignature", "com.atproto.identity.updateHandle"]);
}

/// All of these have points of their own, as nobody knows what else an account has written. A name that isn't a method's would do nothing.
#[test]
fn what_the_owner_needs_has_points_of_its_own() {
    let own: BTreeSet<&str> = APART.iter().map(|purse| purse.name).collect();
    assert_eq!(own.len(), APART.len());
    for name in NEEDED {
        assert!(own.contains(name), "{name}");
    }
    for name in own {
        assert!(ROUTES.iter().chain(&OAUTH).any(|route| route.nsid == name && route.verb == Verb::Post), "{name}");
    }
}
