//! Anything that people do in spaces, in any order, one after the other or at the same moment, against a small model of what is there then. After each step all lists are compared with the
//! model, and all rows with each other (whole.rs).

use super::{NOTE, Person, members, person, whole};
use crate::world::{Ask, Reply, World, now_ms};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

const NAMES: [&str; 3] = ["alice", "bob", "carol"];
const KEYS: [&str; 2] = ["one", "two"];
const FILES: [&str; 3] = ["the first file", "the second", "a third"];

struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((bits ^ (bits >> 31)) % most as u64) as usize
    }
}

/// A space, by its authority and which of its keys it has.
type Space = (usize, usize);

#[derive(Clone, Default, Debug)]
struct Host {
    is_open: bool,
    /// Who may read and write
    members: BTreeMap<usize, (bool, bool)>,
    /// The digest of each writer's repository as it was when the space last took notice, or none if they were removed.
    writers: BTreeMap<usize, Option<String>>,
}

/// A record's text, and which file it names.
type Record = (String, Option<usize>);

#[derive(Clone, Default, Debug)]
struct Model {
    hosts: BTreeMap<Space, Host>,
    /// Those that were deleted, and didn't come back.
    gone: BTreeSet<Space>,
    repositories: BTreeMap<(usize, Space), BTreeMap<String, Record>>,
    public: BTreeMap<(usize, String), usize>,
    /// Which files are here.
    files: BTreeSet<(usize, usize)>,
    /// Which files repositories named that were deleted, cleared or replaced, and that nobody has swept yet.
    left: BTreeSet<(usize, usize)>,
}

#[derive(Clone, Debug)]
enum Act {
    Make(Space, bool),
    Delete(Space),
    Create(usize, Space, String, Record),
    Put(usize, Space, String, Record),
    Remove(usize, Space, String),
    /// Some of the three before at once
    Many(usize, Space, Vec<Act>),
    Clear(usize, Space),
    Invite(Space, usize, bool, bool),
    Expel(Space, usize),
    Forget(Space, usize),
    Open(Space, bool),
    Upload(usize, usize),
    Publish(usize, String, usize),
    Retract(usize, String),
    Import(usize, Space, BTreeMap<String, Record>),
}

impl Model {
    fn names(&self, who: usize, file: usize) -> bool {
        self.repositories.iter().any(|(at, records)| at.0 == who && records.values().any(|record| record.1 == Some(file)))
            || self.public.iter().any(|(at, one)| at.0 == who && *one == file)
    }

    /// The files go that were named before and aren't any more.
    fn after(&mut self, who: usize, before: &[bool]) {
        for file in 0..FILES.len() {
            if before[file] && !self.names(who, file) && !self.left.contains(&(who, file)) {
                self.files.remove(&(who, file));
            }
        }
    }

    fn may_write(&self, who: usize, space: Space) -> bool {
        self.hosts.get(&space).is_some_and(|host| who == space.0 || host.members.get(&who).map_or(host.is_open, |member| member.1))
    }

    /// Everything goes that the account has there. Its files go later.
    fn end(&mut self, who: usize, space: Space) {
        for (_, file) in self.repositories.remove(&(who, space)).unwrap_or_default().into_values() {
            self.left.extend(file.map(|file| (who, file)));
        }
    }

    /// Does it, and gives the status that is due and whose repository has a new commit.
    fn act(&mut self, act: &Act) -> (u16, Option<(usize, Space)>) {
        match act.clone() {
            Act::Make(space, is_open) => {
                if self.hosts.contains_key(&space) {
                    return (400, None);
                }
                self.gone.remove(&space);
                self.hosts.insert(space, Host { is_open, ..Host::default() });
                (200, None)
            }
            Act::Delete(space) => {
                if self.hosts.remove(&space).is_none() {
                    return (if self.gone.contains(&space) { 200 } else { 400 }, None);
                }
                self.gone.insert(space);
                self.end(space.0, space);
                (200, None)
            }
            Act::Create(who, space, ..) | Act::Put(who, space, ..) | Act::Remove(who, space, _) | Act::Many(who, space, _) => {
                let all = if let Act::Many(_, _, all) = act { all.clone() } else { vec![act.clone()] };
                let is_there = |rkey: &str| self.repositories.get(&(who, space)).is_some_and(|records| records.contains_key(rkey));
                let is_many = matches!(act, Act::Many(..));
                let changes = all.iter().any(|one| !matches!(one, Act::Remove(_, _, rkey) if !is_there(rkey) && !is_many));
                if !changes {
                    return (200, None);
                }
                if who == space.0 && !self.hosts.contains_key(&space) {
                    return (400, None);
                }
                // Nobody may name what isn't here.
                let has = |act: &Act| !matches!(act, Act::Create(.., (_, Some(file))) | Act::Put(.., (_, Some(file))) if !self.files.contains(&(who, *file)));
                if !all.iter().all(has) {
                    return (400, None);
                }
                let mut next = self.repositories.get(&(who, space)).cloned().unwrap_or_default();
                for one in &all {
                    match one {
                        Act::Create(_, _, rkey, record) if !next.contains_key(rkey) => drop(next.insert(rkey.clone(), record.clone())),
                        // applyWrites wants to know which, and putRecord finds out by itself.
                        Act::Put(_, _, rkey, record) if !is_many || next.contains_key(rkey) => drop(next.insert(rkey.clone(), record.clone())),
                        Act::Remove(_, _, rkey) if next.contains_key(rkey) => drop(next.remove(rkey)),
                        _ => return (400, None),
                    }
                }
                let before = [0, 1, 2].map(|file| self.names(who, file));
                self.repositories.insert((who, space), next);
                self.after(who, &before);
                (200, Some((who, space)))
            }
            Act::Clear(who, space) => {
                if self.repositories.get(&(who, space)).is_none_or(|records| records.is_empty()) {
                    return (200, None);
                }
                self.end(who, space);
                self.repositories.insert((who, space), BTreeMap::new());
                (200, Some((who, space)))
            }
            Act::Invite(space, who, reads, writes) => {
                let Some(host) = self.hosts.get_mut(&space) else { return (400, None) };
                host.members.insert(who, (reads, writes));
                if !writes {
                    host.writers.entry(who).and_modify(|digest| *digest = None);
                }
                (200, None)
            }
            Act::Expel(space, who) => {
                let Some(host) = self.hosts.get_mut(&space) else { return (400, None) };
                // Whoever isn't a member stays a writer, if they are that.
                if host.members.remove(&who).is_some() {
                    host.writers.entry(who).and_modify(|digest| *digest = None);
                }
                (200, None)
            }
            Act::Forget(space, who) => {
                let Some(host) = self.hosts.get_mut(&space) else { return (400, None) };
                host.writers.entry(who).and_modify(|digest| *digest = None);
                (200, None)
            }
            Act::Open(space, is_open) => {
                let Some(host) = self.hosts.get_mut(&space) else { return (400, None) };
                host.is_open = is_open;
                (200, None)
            }
            Act::Upload(who, file) => {
                self.files.insert((who, file));
                (200, None)
            }
            Act::Publish(who, rkey, file) => {
                if !self.files.contains(&(who, file)) || self.public.contains_key(&(who, rkey.clone())) {
                    return (400, None);
                }
                self.public.insert((who, rkey), file);
                (200, None)
            }
            Act::Retract(who, rkey) => {
                let before = [0, 1, 2].map(|file| self.names(who, file));
                self.public.remove(&(who, rkey));
                self.after(who, &before);
                (200, None)
            }
            Act::Import(who, space, records) => {
                if who == space.0 && !self.hosts.contains_key(&space) {
                    return (400, None);
                }
                self.end(who, space);
                self.repositories.insert((who, space), records);
                // The space's own list is the business of its file.
                (200, if who == space.0 { None } else { Some((who, space)) })
            }
        }
    }

    fn sweep(&mut self) {
        for (who, file) in std::mem::take(&mut self.left) {
            if !self.names(who, file) {
                self.files.remove(&(who, file));
            }
        }
    }
}

struct Play {
    world: World,
    people: Vec<Person>,
    cids: Vec<String>,
    model: Model,
}

impl Play {
    fn new() -> Play {
        let world = World::new();
        let people: Vec<Person> = NAMES.iter().map(|name| person(&world, name)).collect();
        let cids = FILES.iter().map(|file| cbor::Cid::of(cbor::Codec::Raw, file.as_bytes()).to_text()).collect();
        Play { world, people, cids, model: Model::default() }
    }

    fn name(&self, space: Space) -> String {
        format!("at:space/{}/com.example.forum/{}", self.people[space.0].did, KEYS[space.1])
    }

    fn record(&self, record: &Record) -> String {
        match record.1 {
            Some(file) => format!(
                r#"{{"$type":"{NOTE}","text":"{}","file":{{"$type":"blob","ref":{{"$link":"{}"}},"mimeType":"text/plain","size":{}}}}}"#,
                record.0,
                self.cids[file],
                FILES[file].len()
            ),
            None => format!(r#"{{"$type":"{NOTE}","text":"{}"}}"#, record.0),
        }
    }

    fn ask(&self, act: &Act) -> Ask {
        let policy = |is_open: bool| members(&format!(r#""publicRead":true,"publicWrite":{is_open}"#));
        let (who, nsid, body) = match act {
            Act::Make(space, is_open) => (space.0, "space.createSpace", format!(r#"{{"spaceType":"com.example.forum","skey":"{}","policy":{}}}"#, KEYS[space.1], policy(*is_open))),
            Act::Delete(space) => (space.0, "space.deleteSpace", format!(r#"{{"space":"{}"}}"#, self.name(*space))),
            Act::Create(who, space, rkey, record) | Act::Put(who, space, rkey, record) => {
                let body = format!(r#"{{"space":"{}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{}}}"#, self.name(*space), self.people[*who].did, self.record(record));
                (*who, if matches!(act, Act::Create(..)) { "space.createRecord" } else { "space.putRecord" }, body)
            }
            Act::Remove(who, space, rkey) => {
                (*who, "space.deleteRecord", format!(r#"{{"space":"{}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}"}}"#, self.name(*space), self.people[*who].did))
            }
            Act::Many(who, space, all) => {
                let one = |act: &Act| {
                    let (kind, rkey, value) = match act {
                        Act::Create(_, _, rkey, record) => ("create", rkey, format!(r#","value":{}"#, self.record(record))),
                        Act::Put(_, _, rkey, record) => ("update", rkey, format!(r#","value":{}"#, self.record(record))),
                        Act::Remove(_, _, rkey) => ("delete", rkey, String::new()),
                        _ => unreachable!(),
                    };
                    format!(r#"{{"$type":"com.atproto.space.applyWrites#{kind}","collection":"{NOTE}","rkey":"{rkey}"{value}}}"#)
                };
                let writes: Vec<String> = all.iter().map(one).collect();
                (*who, "space.applyWrites", format!(r#"{{"space":"{}","repo":"{}","writes":[{}]}}"#, self.name(*space), self.people[*who].did, writes.join(",")))
            }
            Act::Clear(who, space) => (*who, "space.clearRecords", format!(r#"{{"space":"{}","repo":"{}"}}"#, self.name(*space), self.people[*who].did)),
            Act::Invite(space, who, reads, writes) => {
                (space.0, "memberspace.putMembers", format!(r#"{{"space":"{}","members":[{{"did":"{}","read":{reads},"write":{writes}}}]}}"#, self.name(*space), self.people[*who].did))
            }
            Act::Expel(space, who) => (space.0, "memberspace.removeMembers", format!(r#"{{"space":"{}","dids":["{}"]}}"#, self.name(*space), self.people[*who].did)),
            Act::Forget(space, who) => (space.0, "space.removeWriter", format!(r#"{{"space":"{}","repo":"{}"}}"#, self.name(*space), self.people[*who].did)),
            Act::Open(space, is_open) => (space.0, "space.updateSpace", format!(r#"{{"space":"{}","policy":{}}}"#, self.name(*space), policy(*is_open))),
            Act::Upload(who, file) => return Ask::upload("com.atproto.repo.uploadBlob", "text/plain", FILES[*file].as_bytes()).bearer(&self.people[*who].token),
            Act::Publish(who, rkey, file) => {
                let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{}}}"#, self.people[*who].did, self.record(&(String::new(), Some(*file))));
                (*who, "repo.createRecord", body)
            }
            Act::Retract(who, rkey) => (*who, "repo.deleteRecord", format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}"}}"#, self.people[*who].did)),
            Act::Import(who, space, records) => {
                let records = records.iter().map(|(rkey, record)| {
                    let json = json::parse(self.record(record).as_bytes(), &cbor::Limits::RECORD).ok().unwrap();
                    let mut bytes = Vec::new();
                    cbor::encode(&json::to_value(&json).ok().unwrap(), &mut bytes);
                    (format!("{NOTE}/{rkey}"), bytes)
                });
                let file = super::moving::file(&self.people[*who].did, &self.name(*space), &records.collect(), true);
                return Ask::upload("com.atproto.space.importRepo", "application/vnd.dasl.star", &file).bearer(&self.people[*who].token);
            }
        };
        Ask::post(&format!("com.atproto.{nsid}"), &body).bearer(&self.people[who].token)
    }

    fn get(&self, who: usize, nsid: &str, space: Space) -> Reply {
        let query = format!("space={}&repo={}&limit=100", self.name(space), self.people[who].did);
        self.people[who].get(&self.world, &format!("com.atproto.space.{nsid}"), &query)
    }

    /// The model does these one after the other, and hears what digests there are now. `false`: not in this order.
    fn believe(&mut self, acts: &[(&Act, u16)]) -> bool {
        for (act, status) in acts {
            let (due, wrote) = self.model.act(act);
            if *status != due {
                eprintln!("{status} and not {due}: {act:?}");
                return false;
            }
            if let Some((who, space)) = wrote
                && self.model.may_write(who, space)
            {
                let query = format!("space={}&repo={}", self.name(space), self.people[who].did);
                let commit = self.people[who].get(&self.world, "com.atproto.space.getLatestCommit", &query);
                // If the other one has deleted all of it, the list is gone too.
                let digest = if commit.status == 200 { commit.at("commit/data/$bytes") } else { String::new() };
                self.model.hosts.get_mut(&space).unwrap().writers.insert(who, Some(digest));
            }
        }
        true
    }

    fn compare(&self) {
        whole::check(&self.world);
        for who in 0..NAMES.len() {
            for space in (0..NAMES.len()).flat_map(|owner| [(owner, 0), (owner, 1)]) {
                let records = self.model.repositories.get(&(who, space)).cloned().unwrap_or_default();
                let list = self.get(who, "listRecords", space).ok();
                let mut seen = BTreeMap::new();
                for at in 0..100 {
                    if !list.has(&format!("records/{at}")) {
                        break;
                    }
                    let cid = list.has(&format!("records/{at}/value/file")).then(|| list.at(&format!("records/{at}/value/file/ref/$link")));
                    seen.insert(list.at(&format!("records/{at}/rkey")), (list.at(&format!("records/{at}/value/text")), cid.map(|cid| self.cids.iter().position(|one| *one == cid).unwrap())));
                }
                assert_eq!(seen, records, "{}'s records in {space:?}", NAMES[who]);
                for (file, cid) in self.cids.iter().enumerate() {
                    let is_there = self.model.files.contains(&(who, file)) && records.values().any(|record| record.1 == Some(file));
                    let query = format!("space={}&repo={}&cid={cid}", self.name(space), self.people[who].did);
                    let reply = self.people[who].get(&self.world, "com.atproto.space.getBlob", &query);
                    let what = || format!("{:?} {:?}", crate::accounts::steps::rows(&self.world, who as u32 + 1, "").into_iter().filter(|row| row.0.contains(cid.as_str())).map(|row| (row.0, String::from_utf8_lossy(&row.1).into_owned())).collect::<Vec<_>>(), std::fs::read_dir(self.world.server.config.blobs.join((who + 1).to_string())).map(|all| all.count()));
                    assert_eq!(reply.status == 200, is_there, "{}'s file {file} in {space:?}: {} {}", NAMES[who], reply.text(), what());
                }
            }
            for (file, cid) in self.cids.iter().enumerate() {
                let is_there = self.model.files.contains(&(who, file)) && self.model.public.iter().any(|(at, one)| at.0 == who && *one == file);
                let reply = self.world.ask(&Ask::get("com.atproto.sync.getBlob", &format!("did={}&cid={cid}", self.people[who].did)));
                assert_eq!(reply.status == 200, is_there, "{}'s file {file} in public: {}", NAMES[who], reply.text());
            }
        }
        for (space, host) in &self.model.hosts {
            let owner = &self.people[space.0];
            let list = owner.get(&self.world, "com.atproto.memberspace.listMembers", &format!("space={}", self.name(*space))).ok();
            let members: BTreeMap<String, String> = (0..3).filter(|at| list.has(&format!("members/{at}"))).map(|at| (list.at(&format!("members/{at}/did")), format!("{} {}", list.at(&format!("members/{at}/read")), list.at(&format!("members/{at}/write"))))).collect();
            assert_eq!(members, host.members.iter().map(|(who, may)| (self.people[*who].did.clone(), format!("{} {}", may.0, may.1))).collect(), "members of {space:?}");
            let syncer = super::Syncer::new(&self.world, &self.name(*space), owner);
            let list = self.world.ask(&syncer.signed(Ask::get("com.atproto.space.listWriters", &format!("space={}", self.name(*space))), &owner.did)).ok();
            let writers: BTreeMap<String, String> = (0..3).filter(|at| list.has(&format!("repos/{at}/data"))).map(|at| (list.at(&format!("repos/{at}/repo")), list.at(&format!("repos/{at}/data/$bytes")))).collect();
            let due = host.writers.iter().filter_map(|(who, digest)| Some((self.people[*who].did.clone(), digest.clone()?))).collect();
            assert_eq!(writers, due, "writers of {space:?}");
        }
    }

    fn choose(&self, dice: &mut Dice, count: usize) -> Act {
        let who = dice.below(NAMES.len());
        // Mostly in few spaces, so that something is there.
        let space = if dice.below(4) > 0 { (0, 0) } else { (dice.below(NAMES.len()), dice.below(KEYS.len())) };
        let rkey = ["a", "b", "c", "d"][dice.below(4)].to_string();
        let file = (dice.below(2) == 0).then(|| dice.below(FILES.len()));
        let record = (format!("number {count}"), file);
        let other = dice.below(NAMES.len());
        let is_open = dice.below(2) == 0;
        match dice.below(30) {
            0..3 => Act::Make(space, is_open),
            3 => Act::Delete(space),
            4..8 => Act::Create(who, space, rkey, record),
            8..11 => Act::Put(who, space, rkey, record),
            11..14 => Act::Remove(who, space, rkey),
            14..17 => {
                let there = self.model.repositories.get(&(who, space)).cloned().unwrap_or_default();
                let mut all = Vec::new();
                for rkey in ["a", "b", "c", "d"].map(String::from) {
                    let record = (format!("number {count}"), (dice.below(2) == 0).then(|| dice.below(FILES.len())));
                    match (there.contains_key(&rkey), dice.below(3)) {
                        (false, 0) => all.push(Act::Create(who, space, rkey, record)),
                        (true, 0) => all.push(Act::Put(who, space, rkey, record)),
                        (true, 1) => all.push(Act::Remove(who, space, rkey)),
                        _ => {}
                    }
                }
                if all.is_empty() { Act::Create(who, space, rkey, record) } else { Act::Many(who, space, all) }
            }
            17 => Act::Clear(who, space),
            18 | 19 => Act::Invite(space, other, dice.below(2) == 0, dice.below(2) == 0),
            20 => Act::Expel(space, other),
            21 => Act::Forget(space, other),
            22 => Act::Open(space, is_open),
            23..26 => Act::Upload(who, file.unwrap_or(0)),
            26 => Act::Publish(who, rkey, file.unwrap_or(0)),
            27 => Act::Retract(who, rkey),
            _ => Act::Import(who, space, (0..dice.below(4)).map(|at| (["a", "b", "c", "d"][at].to_string(), (format!("number {count}"), (dice.below(2) == 0).then(|| dice.below(FILES.len()))))).collect()),
        }
    }
}

fn play(seed: u64, steps: usize) {
    let mut dice = Dice(seed);
    let mut play = Play::new();
    let mut said = Vec::new();
    for count in 0..steps {
        let act = play.choose(&mut dice, count);
        // An upload is asked to come again while something is being swept that named the file.
        if matches!(act, Act::Upload(..)) || dice.below(5) == 0 {
            said.push("The courier".to_string());
            play.world.deliver();
            play.model.sweep();
        }
        if dice.below(25) == 0 {
            said.push("Restart".to_string());
            // The directory is another server.
            let net = std::mem::take(&mut *play.world.net.lock().unwrap());
            play.world.restart(|_| ());
            *play.world.net.lock().unwrap() = net;
        }
        let mut other = None;
        if dice.below(3) == 0 {
            // Another one comes in between, and is done first.
            let second = play.choose(&mut dice, 1000 + count);
            // Of an import into the authority's own repository the space's list says nothing, so what the other one did there is still in it. But the model asks only now what that was.
            let is_own = matches!(act, Act::Import(who, space, _) if who == space.0);
            if !is_own && !matches!(second, Act::Upload(..) | Act::Import(..)) {
                let (ask, status) = (play.ask(&second), Arc::new(Mutex::new(None)));
                let (server, sees) = (play.world.server.clone(), status.clone());
                play.world.server.store.standin_meanwhile(Box::new(move || {
                    let mut job = ask.job();
                    let response = loop {
                        match job.run(&server, store::Reads::Wait) {
                            server::Step::Commit(_, response) | server::Step::Answer(response) => break response,
                            server::Step::Cold | server::Step::Again => {}
                            _ => panic!("{} wants something else", ask.nsid),
                        }
                    };
                    job.clean(&server);
                    *sees.lock().unwrap() = Some(response.status);
                }));
                other = Some((second, status));
            }
        }
        said.push(format!("{act:?}{}", other.as_ref().map_or(String::new(), |other| format!(", and before it is done {:?}", other.0))));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let reply = play.world.ask(&play.ask(&act));
            // An upload may be told to come again, or a record in public of what is being swept.
            let first = if reply.status == 503 { None } else { Some((&act, reply.status)) };
            let mut all: Vec<(&Act, u16)> = first.into_iter().collect();
            if let Some((second, status)) = &other {
                match status.lock().unwrap().take() {
                    Some(status) => all.insert(0, (second, status)),
                    // The first one had nothing to write, and the other one would wait for the next batch.
                    None => play.world.server.store.standin_meanwhile(Box::new(|| ())),
                }
            }
            // Of two at the same moment either may have been the first.
            let before = play.model.clone();
            let is_so = play.believe(&all) && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play.compare())).is_ok();
            if !is_so {
                eprintln!("the other way round, step {count}: {act:?} {:?}", other.as_ref().map(|one| &one.0));
                assert!(all.len() == 2, "see above");
                play.model = before;
                all.reverse();
                assert!(play.believe(&all));
                play.compare();
            }
        }));
        if let Err(error) = result {
            eprintln!("seed {seed}, step {count}:\n{}", said.join("\n"));
            std::mem::forget(play);
            std::panic::resume_unwind(error);
        }
    }
    eprintln!("the end of seed {seed}");
    play.world.deliver_at(now_ms() + 100 * 3_600_000);
    play.model.sweep();
    play.compare();
}

#[test]
fn anything_in_any_order() {
    let seeds = std::env::var("SPACES_SEEDS").ok().and_then(|count| count.parse().ok()).unwrap_or(12);
    let first = std::env::var("SPACES_SEED").ok().and_then(|seed| seed.parse().ok()).unwrap_or(1);
    std::thread::scope(|scope| {
        let is_one = std::env::var("SPACES_SAME").is_ok();
        let all: Vec<_> = (first..first + seeds).map(|seed| if is_one { first } else { seed }).map(|seed| scope.spawn(move || play(seed, 120))).collect();
        for one in all {
            one.join().unwrap();
        }
    });
}
