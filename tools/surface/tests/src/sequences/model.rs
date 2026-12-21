//! Who may still do what, in a few sets and without a server. It follows crates/server/DESIGN.md and OAUTH.md, docs/SURFACE.md and the reference, and not how our code does it: that
//! has numbers that go up, digests and rows that expect each other, and this has only sets that become empty.
//!
//! Where those texts say nothing, a comment here says what this goes by. "By our own code" are the places where it can't notice that the code is wrong, only that it changed.

use std::collections::{BTreeMap, BTreeSet};

/// A credential, by its place among all that anybody ever got. `sequences.rs` has the text of each.
pub type Id = usize;

/// Nobody has it yet: what a request would give, before it is made.
pub const NEW: Id = usize::MAX;

/// What a code from a mail is for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Use {
    Confirm,
    Change,
    SignIn,
    End,
    Sign,
    Reset,
    /// The warning to an address that the account had, and the code in it.
    Back,
}

/// What a session began with, or somebody who asks for a token.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    Owner,
    /// Which app password, and whether it is privileged.
    App(Id, bool),
    /// The owner while the account is taken down, with `allowTakendown`.
    Down,
    /// An app that somebody let in with this code.
    Grant(Id),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Code {
    pub id: Id,
    /// When the last mail with it went out, and the first, in minutes.
    last: u64,
    first: u64,
    wrong: u32,
}

/// An address that changed without a code.
#[derive(Clone, PartialEq, Debug)]
pub struct Held {
    /// The address before the first change. It stays with the account.
    pub first: String,
    /// Whom the warning is due to, or how many minutes have gone by since it went out.
    pub clock: Result<u64, String>,
    /// The code in it, once it was seen.
    pub back: Option<Id>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Grant {
    pub access: Id,
    pub refresh: Id,
    /// The tokens that were replaced.
    pub old: BTreeSet<Id>,
}

/// An account.
#[derive(Clone, PartialEq, Debug)]
pub struct Person {
    pub handle: String,
    pub address: String,
    pub password: Id,
    pub is_confirmed: bool,
    pub wants_code: bool,
    pub is_off: bool,
    pub is_down: bool,
    /// By name.
    pub apps: BTreeMap<String, (Id, bool)>,
    pub access: BTreeMap<Id, By>,
    /// With the one that came after it.
    pub refresh: BTreeMap<Id, (By, Option<Id>)>,
    pub codes: BTreeMap<Use, Code>,
    pub resets: Vec<Code>,
    pub held: Option<Held>,
    /// The codes that apps have not used yet, and when they were made.
    pub allowed: BTreeMap<Id, u64>,
    /// What apps have, by the code that it came of.
    pub grants: BTreeMap<Id, Grant>,
    /// Tokens for uploads to this very server.
    pub service: BTreeMap<Id, By>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Model {
    /// In minutes. Time goes by only for what comes in mails, for what waits for a mail, and for the codes of apps.
    pub clock: u64,
    /// By DID.
    pub people: BTreeMap<String, Person>,
    /// The DID that each credential was made for, also if the account is gone.
    pub whose: BTreeMap<Id, String>,
    /// The access tokens that apps got.
    of_apps: BTreeSet<Id>,
    /// Those of somebody whose account was taken down.
    of_the_down: BTreeSet<Id>,
    /// Which accounts are gone, by a token of theirs: another one with the same DID signs with another key.
    of_the_gone: BTreeSet<Id>,
    /// Until when no other mail goes to an address (or for a DID).
    pauses: BTreeMap<(Use, String), u64>,
}

/// What somebody does. A token, a password or a code is named by its `Id`.
#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    /// `did`: brought by its owner.
    SignUp { handle: String, address: String, password: Id, did: Option<String> },
    /// `is_down_fine`: with `allowTakendown`.
    SignIn { who: String, password: Id, code: Option<Id>, is_down_fine: bool },
    Renew { refresh: Id },
    SignOut { refresh: Id },
    MakeApp { token: Id, name: String, is_privileged: bool },
    DropApp { token: Id, name: String },
    AskReset { address: String },
    Reset { code: Id, password: Id },
    AskConfirm { token: Id },
    Confirm { token: Id, address: String, code: Id },
    AskChange { token: Id },
    Change { token: Id, address: String, code: Option<Id> },
    /// The code at sign-in, on or off, with the account's own address.
    Factor { token: Id, address: String, is_on: bool, code: Option<Id> },
    Off { token: Id },
    On { token: Id },
    AskEnd { token: Id },
    End { did: String, password: Id, code: Id },
    AskSign { token: Id },
    Sign { token: Id, code: Id },
    Rename { token: Id, handle: String },
    Write { token: Id },
    /// getSession
    Show { token: Id },
    /// listAppPasswords
    Names { token: Id },
    /// Asks for a password for an app, but without a name for it: whoever may have one hears of that, and gets none.
    AlmostMakeApp { token: Id },
    /// A token to send messages with.
    Chat { token: Id },
    /// A token for an upload to this server, and one with it.
    AskUpload { token: Id },
    Upload { service: Id },
    Allow { who: String, password: Id, code: Option<Id> },
    Begin { login: Id },
    AppRenew { refresh: Id },
    AppGive { token: Id },
    // The operator
    SetPassword { did: String, password: Id },
    SetAddress { did: String, address: String },
    SetHandle { did: String, handle: String },
    Down { did: String },
    Up { did: String },
    Delete { did: String },
    /// getAccountInfo
    Look { did: String },
    /// getSubjectStatus
    State { did: String },
    /// getRepoStatus, which everybody may ask
    Public { did: String },
    // No request
    Minutes(u64),
    /// The thread that warns people looks for what is due.
    Warn,
    /// The process ends, and another one goes on with the rows.
    Restart,
}

/// What the answer has to be.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Fine,
    /// A status, and the names that the error may have, with a `|` between. 0: any refusal, as the texts don't say which.
    No(u16, &'static str),
    /// The texts say nothing of it, so nobody asks it.
    Unclear,
}
use Verdict::{Fine, No};

#[derive(Clone, PartialEq, Debug)]
pub struct Mail {
    /// Which it is of those that came of this step.
    pub number: usize,
    pub to: String,
    pub what: Use,
    /// A warning may have none.
    pub code: Option<Id>,
}

/// What came of a request: the new credentials, and the mails that went out.
#[derive(Clone, Default)]
pub struct Got {
    pub access: Option<Id>,
    pub refresh: Option<Id>,
    pub other: Option<Id>,
    /// Of a new account.
    pub did: Option<String>,
    /// Each is taken out by whoever has caused it. `None`: nothing was sent yet, and whatever is expected will come.
    pub mails: Option<Vec<Mail>>,
}

pub struct Answer {
    pub verdict: Verdict,
    pub events: Vec<String>,
    /// What it says, for a method that only looks.
    pub view: Option<String>,
    /// What doesn't fit, though the answer's status may.
    pub wrong: Option<String>,
}

impl Got {
    pub fn nothing_yet() -> Got {
        Got { access: Some(NEW), refresh: Some(NEW), other: Some(NEW), did: Some("did:plc:new".into()), mails: None }
    }

    fn mail(&mut self, what: Use, to: &str) -> Result<Option<Id>, String> {
        let Some(mails) = &mut self.mails else { return Ok(Some(NEW)) };
        // If there are two, the code of the last one is good.
        let at = mails.iter().rposition(|mail| mail.what == what && mail.to == to).ok_or_else(|| format!("no mail to {to} for {what:?}"))?;
        Ok(mails.remove(at).code)
    }
}

impl Code {
    fn works(&self, clock: u64) -> bool {
        clock < self.last + 15 && clock < self.first + 60 && self.wrong < 10
    }
}

/// For three days after the warning.
const HELD: u64 = 72 * 60;
const BAD_CODE: Verdict = No(400, "InvalidToken|ExpiredToken");
const BAD_SCOPE: Verdict = No(400, "InvalidToken");
const INVALID: Verdict = No(400, "InvalidRequest");
const TOO_SOON: Verdict = No(429, "RateLimitExceeded");
const NOT_IN: Verdict = No(401, "AuthenticationRequired");
const DOWN: Verdict = No(401, "AccountTakedown");
const REFUSED: Verdict = No(0, "");

/// Whether a method takes a session.
type Takes = fn(By) -> bool;

fn owner(by: By) -> bool {
    by == By::Owner
}

fn leaver(by: By) -> bool {
    matches!(by, By::Owner | By::Down)
}

/// "access": also an app password's.
fn anybody(by: By) -> bool {
    matches!(by, By::Owner | By::App(..))
}

fn privileged(by: By) -> bool {
    matches!(by, By::Owner | By::App(_, true))
}

impl Person {
    fn state(&self) -> &'static str {
        match (self.is_down, self.is_off) {
            (true, _) => "takendown",
            (_, true) => "deactivated",
            _ => "active",
        }
    }

    fn view(&self) -> String {
        format!("{} {} {} {} {}", self.handle, self.address, self.is_confirmed, self.wants_code, self.state())
    }

    /// No session goes on, nor any app that was let in.
    fn put_out(&mut self) {
        self.access.clear();
        self.refresh.clear();
        self.allowed.clear();
        self.grants.clear();
        self.service.clear();
    }

    /// As a new password does.
    fn put_out_all(&mut self) {
        self.put_out();
        self.apps.clear();
        self.resets.clear();
    }

    fn forget_codes(&mut self) {
        self.codes.clear();
        self.resets.clear();
    }

    fn end_grant(&mut self, login: Id) {
        self.grants.remove(&login);
        self.service.retain(|_, by| *by != By::Grant(login));
    }
}

impl Model {
    /// As another process sees it: it doesn't know whom it has mailed, nor how often somebody guessed.
    pub fn restarted(&self) -> Model {
        let mut model = self.clone();
        model.pauses.clear();
        for person in model.people.values_mut() {
            person.codes.values_mut().chain(&mut person.resets).for_each(|code| code.wrong = 0);
        }
        model
    }

    /// Whose address this is. One that is held has two.
    pub fn at_address(&self, address: &str) -> Option<String> {
        let is_theirs = |person: &Person| person.address == address || person.held.as_ref().is_some_and(|held| held.first == address);
        self.people.iter().find(|(_, person)| is_theirs(person)).map(|(did, _)| did.clone())
    }

    pub fn by_handle(&self, handle: &str) -> Option<String> {
        self.people.iter().find(|(_, person)| person.handle == handle).map(|(did, _)| did.clone())
    }

    pub fn who(&self, name: &str) -> Option<String> {
        if name.starts_with("did:") {
            self.people.contains_key(name).then(|| name.to_string())
        } else if name.contains('@') {
            self.at_address(name)
        } else {
            self.by_handle(name)
        }
    }

    /// Whose access token this is, and what began the session. An app's has its grant.
    fn holder(&self, token: Id) -> Option<(String, By)> {
        for (did, person) in &self.people {
            if let Some(by) = person.access.get(&token) {
                return Some((did.clone(), *by));
            }
            if let Some((login, _)) = person.grants.iter().find(|(_, grant)| grant.access == token) {
                return Some((did.clone(), By::Grant(*login)));
            }
        }
        None
    }

    /// What somebody hears who comes with a token that is no longer good.
    fn over(&self, token: Id) -> Verdict {
        match self.whose.get(&token).and_then(|did| self.people.get(did)) {
            None => REFUSED,
            Some(person) if person.is_down => DOWN,
            Some(_) => No(400, "ExpiredToken"),
        }
    }

    /// Its account is gone, no other one has the DID, and the methods for a session would take it.
    fn is_gone(&self, token: Id) -> bool {
        self.whose.get(&token).is_some_and(|did| !self.people.contains_key(did)) && !self.of_the_down.contains(&token)
    }

    fn remove(&mut self, did: &str) {
        self.of_the_gone.extend(self.whose.iter().filter(|(_, other)| *other == did).map(|(id, _)| *id));
        self.people.remove(did);
        // The next one with this DID is another account, and the texts count the pause by account.
        self.pauses.remove(&(Use::Reset, did.to_string()));
    }

    fn let_in(&self, token: Id, takes: Takes) -> Result<String, Verdict> {
        match self.holder(token) {
            Some((did, by)) if takes(by) => Ok(did),
            Some(_) => Err(BAD_SCOPE),
            None => Err(self.over(token)),
        }
    }

    /// Looks at a code, and counts it if it is wrong. `is_used`: it won't work again.
    fn code(&mut self, did: &str, what: Use, code: Id, is_used: bool) -> Result<(), Verdict> {
        let clock = self.clock;
        let person = self.people.get_mut(did).unwrap();
        let Some(waits) = person.codes.get_mut(&what).filter(|waits| waits.works(clock)) else { return Err(BAD_CODE) };
        if waits.id != code {
            waits.wrong += 1;
            return Err(BAD_CODE);
        }
        if is_used {
            person.codes.remove(&what);
        }
        // Whoever has it has read the mail, whatever comes of the request.
        let address = person.address.clone();
        self.pauses.remove(&(what, address));
        Ok(())
    }

    /// Mails a code to the account's address.
    fn mail(&mut self, did: &str, what: Use, got: &mut Got) -> Result<Result<(), Verdict>, String> {
        let clock = self.clock;
        let person = self.people.get_mut(did).unwrap();
        let address = person.address.clone();
        let mut places = vec![(what, address.clone())];
        if what == Use::Reset {
            places.push((what, did.to_string()));
        }
        let good: Vec<&Code> = if what == Use::Reset { person.resets.iter().collect() } else { person.codes.get(&what).into_iter().collect() };
        let good: Vec<&Code> = good.into_iter().filter(|code| code.works(clock)).collect();
        // Also after a restart, since the rows know of a mail too if its code still works. All else is forgotten with the process.
        if good.iter().any(|code| clock < code.last + 2) {
            return Ok(Ok(()));
        }
        if places.iter().any(|place| self.pauses.get(place).is_some_and(|until| clock < *until)) {
            // The last mail came of a request that wrote nothing. If a code is good for another mail, that had the same one.
            let is_same = what != Use::Reset && good.iter().any(|code| clock < code.first + 45);
            return Ok(if is_same { Ok(()) } else { Err(TOO_SOON) });
        }
        let id = got.mail(what, &address)?.ok_or("a mail without a code")?;
        let new = Code { id, last: clock, first: clock, wrong: 0 };
        if what == Use::Reset {
            if id != NEW && person.resets.iter().any(|code| code.id == id) {
                return Err("two mails have the same code for a new password".into());
            }
            person.resets.retain(|code| code.works(clock));
            person.resets.push(new);
        } else {
            match person.codes.get_mut(&what) {
                Some(code) if code.works(clock) && clock < code.first + 45 => {
                    if id != NEW && code.id != id {
                        return Err(format!("the next mail for {what:?} has another code, though the first still works"));
                    }
                    code.last = clock;
                }
                Some(code) if code.id == id && id != NEW => return Err(format!("a code for {what:?} that is over is mailed again")),
                _ => drop(person.codes.insert(what, new)),
            }
        }
        for place in places {
            self.pauses.insert(place, clock + 2);
        }
        self.note(did, &[id]);
        Ok(Ok(()))
    }

    /// A mail went out to this account whose code never was good for anything.
    pub fn lost(&mut self, mail: &Mail, did: Option<String>) {
        if let (Some(code), Some(did)) = (mail.code, &did) {
            self.whose.entry(code).or_insert(did.clone());
        }
        // If the account is still that one.
        if let (Use::Reset, Some(did)) = (mail.what, did.filter(|did| self.people.contains_key(did))) {
            self.pauses.insert((mail.what, did), self.clock + 2);
        }
        self.pauses.insert((mail.what, mail.to.clone()), self.clock + 2);
    }

    /// These are this account's.
    fn note(&mut self, did: &str, new: &[Id]) {
        for id in new {
            self.whose.insert(*id, did.to_string());
        }
    }

    /// This session goes on, as it did before, though its account may be another one by now. Whether that makes a difference.
    pub fn keep_session(&mut self, before: &Model, token: Id) -> bool {
        let Some((did, by)) = before.holder(token).filter(|(_, by)| !matches!(by, By::Grant(_))) else { return false };
        self.people.get_mut(&did).is_some_and(|person| person.access.insert(token, by).is_none())
    }

    /// The code for this is as good as it was before.
    pub fn keep_code(&mut self, before: &Model, did: &str, what: Use) {
        let (Some(person), Some(old)) = (self.people.get_mut(did), before.people.get(did)) else { return };
        if what == Use::Reset {
            person.resets = old.resets.clone();
        } else if let Some(code) = old.codes.get(&what) {
            person.codes.insert(what, code.clone());
        }
    }

    pub fn end_session(&mut self, token: Id) {
        self.people.values_mut().for_each(|person| drop(person.access.remove(&token)));
    }

    /// Somebody had the right code for this in their hands, though it did them no good, as something else changed the account meanwhile.
    pub fn was_read(&mut self, before: &Model, code: Id, what: Use) {
        if let Some((did, person)) = before.whose.get(&code).and_then(|did| before.people.get_key_value(did)) {
            let is_good = |one: &Code| one.id == code && one.works(before.clock);
            if !(if what == Use::Reset { person.resets.iter().any(is_good) } else { person.codes.get(&what).is_some_and(is_good) }) {
                return;
            }
            for place in [person.address.clone(), did.clone()] {
                self.pauses.remove(&(what, place));
            }
        }
    }

    fn pass(&mut self, minutes: u64) {
        self.clock += minutes;
        let clock = self.clock;
        self.pauses.retain(|_, until| clock < *until);
        for person in self.people.values_mut().filter(|person| !person.is_down) {
            if let Some(held) = &mut person.held
                && let Ok(since) = &mut held.clock
            {
                *since += minutes;
                if *since >= HELD {
                    person.held = None;
                }
            }
        }
    }

    /// Does this, and says what has to be heard of it. What was refused changes nothing but the count of wrong codes, or what the texts say.
    pub fn act(&mut self, action: &Action, got: &mut Got) -> Answer {
        let mut answer = Answer { verdict: Fine, events: Vec::new(), view: None, wrong: None };
        match self.act_or_not(action, got, &mut answer) {
            Ok(Ok(())) => {}
            Ok(Err(verdict)) => answer.verdict = verdict,
            Err(wrong) => answer.wrong = Some(wrong),
        }
        answer
    }

    /// The outer error is what doesn't fit, the inner one a refusal.
    fn act_or_not(&mut self, action: &Action, got: &mut Got, answer: &mut Answer) -> Result<Result<(), Verdict>, String> {
        /// A refusal ends it here.
        macro_rules! may {
            ($what:expr) => {
                match $what {
                    Ok(value) => value,
                    Err(verdict) => return Ok(Err(verdict)),
                }
            };
        }
        let new = |id: Option<Id>, what: &str| id.ok_or_else(|| format!("no {what} in the answer"));
        let mut tell = |did: &str, what: String| answer.events.push(format!("{did} {what}"));
        match action {
            Action::SignUp { handle, address, password, did } => {
                if self.by_handle(handle).is_some() || self.at_address(address).is_some() {
                    return Ok(Err(INVALID));
                }
                if did.as_ref().is_some_and(|did| self.people.contains_key(did)) {
                    return Ok(Err(No(400, "AlreadyExists")));
                }
                let (access, refresh) = (new(got.access, "access token")?, new(got.refresh, "refresh token")?);
                let is_brought = did.is_some();
                let did = did.clone().or_else(|| got.did.clone()).ok_or("no DID in the answer")?;
                let person = Person {
                    handle: handle.clone(),
                    address: address.clone(),
                    password: *password,
                    is_confirmed: false,
                    wants_code: false,
                    is_off: is_brought,
                    is_down: false,
                    apps: BTreeMap::new(),
                    access: BTreeMap::from([(access, By::Owner)]),
                    refresh: BTreeMap::from([(refresh, (By::Owner, None))]),
                    codes: BTreeMap::new(),
                    resets: Vec::new(),
                    held: None,
                    allowed: BTreeMap::new(),
                    grants: BTreeMap::new(),
                    service: BTreeMap::new(),
                };
                if !is_brought {
                    for what in [format!("#identity {handle}"), "#account active".into(), "#commit".into(), "#sync".into()] {
                        tell(&did, what);
                    }
                }
                self.note(&did, &[access, refresh]);
                self.people.insert(did, person);
            }
            Action::SignIn { who, password, code, is_down_fine } => {
                let did = may!(self.who(who).ok_or(NOT_IN));
                let person = &self.people[&did];
                let is_down = person.is_down;
                let mut by = By::Owner;
                if person.password != *password {
                    let app = person.apps.values().find(|app| app.0 == *password);
                    by = match app {
                        Some((id, is_privileged)) if !is_down => By::App(*id, *is_privileged),
                        _ => return Ok(Err(NOT_IN)),
                    };
                } else if let Some(code) = code {
                    // docs/SURFACE.md: this doesn't use the code up, so who hears of a takedown can ask once more with the same one.
                    may!(self.code(&did, Use::SignIn, *code, *is_down_fine || !is_down));
                } else if person.wants_code {
                    may!(self.mail(&did, Use::SignIn, got)?);
                    return Ok(Err(No(401, "AuthFactorTokenRequired")));
                }
                if is_down && !is_down_fine {
                    return Ok(Err(DOWN));
                }
                let (access, refresh) = (new(got.access, "access token")?, new(got.refresh, "refresh token")?);
                self.note(&did, &[access, refresh]);
                let person = self.people.get_mut(&did).unwrap();
                if is_down {
                    // Its refresh token is never good.
                    person.access.insert(access, By::Down);
                    self.of_the_down.insert(access);
                } else {
                    person.access.insert(access, by);
                    person.refresh.insert(refresh, (by, None));
                }
                answer.view = Some(person.view());
            }
            Action::Renew { refresh } => {
                let Some((did, (by, next))) = self.people.iter().find_map(|(did, person)| Some((did.clone(), *person.refresh.get(refresh)?))) else {
                    return Ok(Err(self.over(*refresh)));
                };
                let (access, after) = (new(got.access, "access token")?, new(got.refresh, "refresh token")?);
                // Whoever comes twice gets the same successor, also if somebody has signed out with that one.
                if next.is_some_and(|next| next != after && after != NEW) {
                    return Err("an old refresh token has another successor".into());
                }
                self.note(&did, &[access, after]);
                let person = self.people.get_mut(&did).unwrap();
                person.access.insert(access, by);
                let after = next.unwrap_or(after);
                person.refresh.insert(*refresh, (by, Some(after)));
                person.refresh.entry(after).or_insert((by, None));
                answer.view = Some(person.view());
            }
            Action::SignOut { refresh } => {
                for person in self.people.values_mut() {
                    person.refresh.remove(refresh);
                }
            }
            Action::MakeApp { token, name, is_privileged } => {
                let did = may!(self.let_in(*token, owner));
                let person = self.people.get_mut(&did).unwrap();
                if person.apps.contains_key(name) {
                    return Ok(Err(INVALID));
                }
                let app = new(got.other, "password")?;
                person.apps.insert(name.clone(), (app, *is_privileged));
                self.note(&did, &[app]);
            }
            Action::AlmostMakeApp { token } => {
                may!(self.let_in(*token, owner));
                return Ok(Err(INVALID));
            }
            // Nobody has any there, and only the token is looked at.
            Action::DropApp { token, .. } if self.is_gone(*token) => {}
            Action::Names { token } if self.is_gone(*token) => answer.view = Some(String::new()),
            Action::DropApp { token, name } => {
                let did = may!(self.let_in(*token, anybody));
                let person = self.people.get_mut(&did).unwrap();
                if let Some((id, _)) = person.apps.remove(name) {
                    let is_its = |by: &By| matches!(by, By::App(other, _) if *other == id);
                    person.access.retain(|_, by| !is_its(by));
                    person.refresh.retain(|_, (by, _)| !is_its(by));
                    person.service.retain(|_, by| !is_its(by));
                }
            }
            Action::Names { token } => {
                let did = may!(self.let_in(*token, anybody));
                answer.view = Some(self.people[&did].apps.iter().map(|(name, app)| format!("{name} {}", app.1)).collect::<Vec<_>>().join(", "));
            }
            Action::AskReset { address } => {
                let did = may!(self.at_address(address).ok_or(INVALID));
                if self.people[&did].held.is_some() {
                    return Ok(Err(INVALID));
                }
                may!(self.mail(&did, Use::Reset, got)?);
            }
            Action::Reset { code, password } => {
                let clock = self.clock;
                let has = |person: &Person| person.resets.iter().any(|reset| reset.id == *code && reset.works(clock));
                let did = may!(self.people.iter().find(|(_, person)| has(person)).map(|(did, _)| did.clone()).ok_or(BAD_CODE));
                let person = self.people.get_mut(&did).unwrap();
                if person.held.is_some() {
                    return Ok(Err(INVALID));
                }
                person.password = *password;
                person.is_confirmed = true;
                person.put_out_all();
                for place in [person.address.clone(), did] {
                    self.pauses.remove(&(Use::Reset, place));
                }
            }
            Action::AskConfirm { token } => {
                let did = may!(self.let_in(*token, owner));
                may!(self.mail(&did, Use::Confirm, got)?);
            }
            Action::Confirm { token, address, code } => {
                let did = may!(self.let_in(*token, owner));
                if self.people[&did].address != *address {
                    return Ok(Err(No(400, "InvalidEmail")));
                }
                may!(self.code(&did, Use::Confirm, *code, true));
                self.people.get_mut(&did).unwrap().is_confirmed = true;
            }
            Action::AskChange { token } => {
                let did = may!(self.let_in(*token, owner));
                let person = &self.people[&did];
                let is_held = person.held.is_some();
                answer.view = Some((person.is_confirmed || is_held).to_string());
                // docs/SURFACE.md: whoever is held is always told to enter a code, and gets one also at an address that isn't confirmed.
                if person.is_confirmed || is_held {
                    let sent = self.mail(&did, Use::Change, got)?;
                    if !is_held {
                        may!(sent);
                    }
                }
            }
            Action::Change { token, address, code } => {
                let did = may!(self.let_in(*token, owner));
                let is_somebodys = self.at_address(address).is_some_and(|other| other != did);
                let person = &self.people[&did];
                if let Some(code) = code {
                    let back = person.held.as_ref().filter(|held| held.back == Some(*code));
                    if let Some(held) = back {
                        if held.first != *address {
                            // By our own code, which of the two. The texts only say that it is refused.
                            return Ok(Err(No(400, "InvalidRequest|InvalidToken")));
                        }
                        let person = self.people.get_mut(&did).unwrap();
                        (person.address, person.is_confirmed, person.wants_code, person.held) = (address.clone(), true, false, None);
                        person.forget_codes();
                        return Ok(Ok(()));
                    }
                    may!(self.code(&did, Use::Change, *code, false));
                    if is_somebodys {
                        return Ok(Err(INVALID));
                    }
                    may!(self.code(&did, Use::Change, *code, true));
                    let person = self.people.get_mut(&did).unwrap();
                    (person.address, person.is_confirmed, person.wants_code) = (address.clone(), false, false);
                    person.forget_codes();
                    return Ok(Ok(()));
                }
                if person.is_confirmed {
                    return Ok(Err(No(400, "TokenRequired")));
                }
                if person.address == *address {
                    return Ok(Ok(()));
                }
                let is_due = person.held.as_ref().is_some_and(|held| held.clock.is_err());
                match (is_due, is_somebodys) {
                    // The texts don't say which comes first.
                    (true, true) => return Ok(Err(REFUSED)),
                    (true, false) => return Ok(Err(TOO_SOON)),
                    (false, true) => return Ok(Err(INVALID)),
                    (false, false) => {}
                }
                let person = self.people.get_mut(&did).unwrap();
                let old = std::mem::replace(&mut person.address, address.clone());
                (person.is_confirmed, person.wants_code) = (false, false);
                person.forget_codes();
                let (first, back) = person.held.take().map_or((old.clone(), None), |held| (held.first, held.back));
                person.held = Some(Held { first, clock: Err(old), back });
            }
            Action::Factor { token, address, is_on, code } => {
                let did = may!(self.let_in(*token, owner));
                let person = &self.people[&did];
                if person.address != *address {
                    if *is_on {
                        return Ok(Err(INVALID));
                    }
                    return self.act_or_not(&Action::Change { token: *token, address: address.clone(), code: *code }, got, answer);
                }
                if *is_on {
                    if !person.is_confirmed || person.held.is_some() {
                        return Ok(Err(INVALID));
                    }
                } else if person.wants_code {
                    match code {
                        Some(code) => may!(self.code(&did, Use::Change, *code, true)),
                        None => {
                            may!(self.mail(&did, Use::Change, got)?);
                            return Ok(Err(No(400, "TokenRequired")));
                        }
                    }
                }
                self.people.get_mut(&did).unwrap().wants_code = *is_on;
            }
            Action::Off { token } => {
                let did = may!(self.let_in(*token, leaver));
                let person = self.people.get_mut(&did).unwrap();
                if !person.is_off {
                    person.is_off = true;
                    tell(&did, format!("#account {}", person.state()));
                }
            }
            Action::On { token } => {
                let did = may!(self.let_in(*token, owner));
                let person = self.people.get_mut(&did).unwrap();
                if person.is_off {
                    person.is_off = false;
                    for what in ["#account active".to_string(), format!("#identity {}", person.handle), "#sync".into()] {
                        tell(&did, what);
                    }
                }
            }
            Action::AskEnd { token } => {
                let did = may!(self.let_in(*token, owner));
                if self.people[&did].held.is_some() {
                    return Ok(Err(INVALID));
                }
                may!(self.mail(&did, Use::End, got)?);
            }
            Action::End { did, password, code } => {
                let person = may!(self.people.get(did).ok_or(INVALID));
                if person.password != *password {
                    return Ok(Err(NOT_IN));
                }
                if person.held.is_some() {
                    return Ok(Err(INVALID));
                }
                let is_down = person.is_down;
                // A right code that is refused for this stays good, as in the reference (deleteAccount.ts).
                may!(self.code(did, Use::End, *code, !is_down));
                if is_down {
                    return Ok(Err(DOWN));
                }
                self.remove(did);
                tell(did, "#account deleted".into());
            }
            Action::AskSign { token } => {
                let did = may!(self.let_in(*token, leaver));
                if self.people[&did].held.is_some() {
                    return Ok(Err(INVALID));
                }
                may!(self.mail(&did, Use::Sign, got)?);
            }
            Action::Sign { token, code } => {
                let did = may!(self.let_in(*token, leaver));
                if self.people[&did].held.is_some() {
                    return Ok(Err(INVALID));
                }
                may!(self.code(&did, Use::Sign, *code, true));
            }
            Action::Rename { token, handle } => {
                let did = may!(self.let_in(*token, anybody));
                if self.by_handle(handle).is_some_and(|other| other != did) {
                    return Ok(Err(No(400, "HandleNotAvailable")));
                }
                self.people.get_mut(&did).unwrap().handle = handle.clone();
                tell(&did, format!("#identity {handle}"));
            }
            Action::Write { token } => {
                let did = match self.holder(*token) {
                    Some((did, By::Grant(_))) => did,
                    None if self.is_apps(*token) => return Ok(Err(self.app_over(*token))),
                    _ => may!(self.let_in(*token, anybody)),
                };
                if self.people[&did].is_off {
                    return Ok(Err(No(401, "AccountDeactivated")));
                }
                tell(&did, "#commit".into());
            }
            Action::Show { token } => {
                let did = may!(self.let_in(*token, anybody));
                answer.view = Some(self.people[&did].view());
            }
            Action::Chat { token } => {
                match self.holder(*token) {
                    // "insufficient access to request a service auth token"
                    Some((_, By::App(_, false))) => return Ok(Err(INVALID)),
                    _ => drop(may!(self.let_in(*token, privileged))),
                }
            }
            Action::AskUpload { token } => {
                let (did, by) = match self.holder(*token) {
                    Some((did, by @ By::Grant(_))) => (did, by),
                    None if self.is_apps(*token) => return Ok(Err(self.app_over(*token))),
                    holder => (may!(self.let_in(*token, anybody)), holder.unwrap().1),
                };
                let service = new(got.other, "token")?;
                self.people.get_mut(&did).unwrap().service.insert(service, by);
                self.note(&did, &[service]);
            }
            Action::Upload { service } => {
                if !self.people.values().any(|person| person.service.contains_key(service)) {
                    return Ok(Err(if self.of_the_gone.contains(service) { REFUSED } else { self.over(*service) }));
                }
            }
            Action::Allow { who, password, code } => {
                let refused = No(400, "");
                let did = may!(self.who(who).ok_or(refused));
                let person = &self.people[&did];
                let is_down = person.is_down;
                if person.password != *password {
                    return Ok(Err(refused));
                }
                if let Some(code) = code {
                    may!(self.code(&did, Use::SignIn, *code, true).map_err(|_| refused));
                } else if person.wants_code {
                    may!(self.mail(&did, Use::SignIn, got)?.map_err(|_| No(429, "")));
                    return Ok(Err(No(200, "")));
                }
                if is_down {
                    return Ok(Err(refused));
                }
                let clock = self.clock;
                let login = new(got.other, "code")?;
                self.people.get_mut(&did).unwrap().allowed.insert(login, clock);
                self.note(&did, &[login]);
            }
            Action::Begin { login } => {
                let clock = self.clock;
                let refused = No(400, "invalid_grant");
                for (did, person) in &mut self.people {
                    if person.allowed.remove(login).is_some_and(|at| clock < at + 5) {
                        let (access, refresh) = (new(got.access, "access token")?, new(got.refresh, "refresh token")?);
                        person.grants.insert(*login, Grant { access, refresh, old: BTreeSet::new() });
                        let did = did.clone();
                        self.of_apps.insert(access);
                        self.note(&did, &[access, refresh]);
                        return Ok(Ok(()));
                    }
                    // Somebody has the whole code who shouldn't.
                    person.end_grant(*login);
                }
                return Ok(Err(refused));
            }
            Action::AppRenew { refresh } => {
                for (did, person) in &mut self.people {
                    let Some((login, grant)) = person.grants.iter_mut().find(|(_, grant)| grant.refresh == *refresh || grant.old.contains(refresh)) else { continue };
                    if grant.refresh != *refresh {
                        let login = *login;
                        person.end_grant(login);
                        break;
                    }
                    grant.old.extend([grant.access, grant.refresh]);
                    let (access, refresh) = (new(got.access, "access token")?, new(got.refresh, "refresh token")?);
                    (grant.access, grant.refresh) = (access, refresh);
                    let did = did.clone();
                    self.of_apps.insert(access);
                    self.note(&did, &[access, refresh]);
                    return Ok(Ok(()));
                }
                return Ok(Err(No(400, "invalid_grant")));
            }
            Action::AppGive { token } => {
                for person in self.people.values_mut() {
                    let found = person.grants.iter().find(|(_, grant)| grant.access == *token || grant.refresh == *token || grant.old.contains(token));
                    let Some((login, grant)) = found else { continue };
                    let login = *login;
                    person.end_grant(login);
                }
            }
            Action::SetPassword { did, password } => {
                let person = may!(self.people.get_mut(did).ok_or(REFUSED));
                person.password = *password;
                person.put_out_all();
            }
            Action::SetAddress { did, address } => {
                let is_somebodys = self.at_address(address).is_some_and(|other| other != *did);
                let person = may!(self.people.get_mut(did).ok_or(REFUSED));
                if is_somebodys {
                    return Ok(Err(INVALID));
                }
                (person.address, person.is_confirmed, person.wants_code, person.held) = (address.clone(), false, false, None);
                person.forget_codes();
            }
            Action::SetHandle { did, handle } => {
                let is_somebodys = self.by_handle(handle).is_some_and(|other| other != *did);
                // Not for an account that is taken down, as in the reference (`validateHandleUpdate`).
                let person = may!(self.people.get_mut(did).filter(|person| !person.is_down).ok_or(REFUSED));
                if is_somebodys {
                    return Ok(Err(No(400, "HandleNotAvailable")));
                }
                person.handle = handle.clone();
                tell(did, format!("#identity {handle}"));
            }
            Action::Down { did } | Action::Up { did } => {
                match self.people.get_mut(did) {
                    None => tell(did, "#account deleted".into()),
                    Some(person) => {
                        person.is_down = matches!(action, Action::Down { .. });
                        person.put_out();
                        tell(did, format!("#account {}", person.state()));
                    }
                }
            }
            Action::Delete { did } => {
                self.remove(did);
                tell(did, "#account deleted".into());
            }
            Action::Look { did } => {
                let person = may!(self.people.get(did).ok_or(No(400, "NotFound")));
                answer.view = Some(format!("{} {} {} {}", person.handle, person.address, person.is_confirmed, person.is_off));
            }
            Action::State { did } => {
                let person = may!(self.people.get(did).ok_or(No(400, "NotFound")));
                answer.view = Some(format!("{} {}", person.is_down, person.is_off));
            }
            Action::Public { did } => {
                let person = may!(self.people.get(did).ok_or(No(400, "RepoNotFound")));
                answer.view = Some(match person.state() {
                    "active" => "true none".to_string(),
                    other => format!("false {other}"),
                });
            }
            Action::Minutes(minutes) => self.pass(*minutes),
            Action::Restart => *self = self.restarted(),
            Action::Warn => {
                let clock = self.clock;
                for (did, person) in self.people.iter_mut().filter(|(_, person)| !person.is_down) {
                    let Some(held) = &mut person.held else { continue };
                    let Err(to) = held.clock.clone() else { continue };
                    let place = (Use::Back, to.clone());
                    if self.pauses.get(&place).is_some_and(|until| clock < *until) {
                        continue;
                    }
                    let code = got.mail(Use::Back, &to)?;
                    // Only the first address gets a code, and always the same one.
                    match (to == held.first, code, held.back) {
                        (true, Some(code), Some(back)) if code != back && code != NEW => return Err("another code to put the address back".into()),
                        (true, Some(code), _) => {
                            held.back = Some(held.back.unwrap_or(code));
                            self.whose.insert(code, did.clone());
                        }
                        (true, None, _) => return Err("a warning to the first address has no code".into()),
                        (false, Some(code), _) if code != NEW => return Err("a warning to another address than the first has a code".into()),
                        (false, ..) => {}
                    }
                    held.clock = Ok(0);
                    self.pauses.insert(place, clock + 2);
                }
            }
        }
        Ok(Ok(()))
    }

    /// Whether this was a token of an app that somebody let in.
    fn is_apps(&self, token: Id) -> bool {
        self.of_apps.contains(&token)
    }

    /// What an app hears whose token is over.
    fn app_over(&self, token: Id) -> Verdict {
        match self.whose.get(&token).and_then(|did| self.people.get(did)) {
            None => REFUSED,
            Some(_) => No(401, "invalid_token|AccountTakedown"),
        }
    }
}
