//! Permissioned spaces, through the whole server but for its sockets.

mod any;
mod asked;
mod hosts;
mod matrix;
mod memory;
mod moving;
mod notices;
mod preparing;
mod restored;
mod review;
mod secrets;
mod switched;
mod turns;
pub mod whole;

use crate::world::{Ask, Reply, World};
use curve::{Curve, SecretKey};
use json::Json;
use space::{MacAnswer, Profile, SpaceRef, check_commit_mac, check_record_mac, encapsulate, sign_use, write_mac_request};
use std::sync::atomic::{AtomicU64, Ordering};

pub const FORUM: &str = "com.example.forum";
pub const NOTE: &str = "com.example.note";
pub const CREATE_SPACE: &str = "com.atproto.space.createSpace";
pub const CREATE: &str = "com.atproto.space.createRecord";
pub const PUT_MEMBERS: &str = "com.atproto.memberspace.putMembers";
pub const AUTHORIZE: &str = "com.atproto.space.authorizeSpaceSync";

/// Somebody who has an account here.
#[derive(Clone)]
pub struct Person {
    pub did: String,
    pub token: String,
}

pub fn person(world: &World, name: &str) -> Person {
    let made = world.account(name);
    Person { did: made.at("did"), token: made.at("accessJwt") }
}

impl Person {
    pub fn post(&self, world: &World, nsid: &str, body: &str) -> Reply {
        world.ask(&Ask::post(nsid, body).bearer(&self.token))
    }

    pub fn get(&self, world: &World, nsid: &str, query: &str) -> Reply {
        world.ask(&Ask::get(nsid, query).bearer(&self.token))
    }

    /// Makes a space with this policy, and gives its name.
    #[track_caller]
    pub fn space(&self, world: &World, key: &str, policy: &str) -> String {
        self.post(world, CREATE_SPACE, &format!(r#"{{"spaceType":"{FORUM}","skey":"{key}","policy":{policy}}}"#)).ok().at("space")
    }

    /// Writes a record, and gives its CID.
    #[track_caller]
    pub fn note(&self, world: &World, space: &str, rkey: &str, text: &str) -> String {
        self.post(world, CREATE, &format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"text":"{text}"}}}}"#, self.did)).ok().at("cid")
    }

    #[track_caller]
    pub fn invite(&self, world: &World, space: &str, did: &str, reads: bool, writes: bool) {
        self.post(world, PUT_MEMBERS, &format!(r#"{{"space":"{space}","members":[{{"did":"{did}","read":{reads},"write":{writes}}}]}}"#)).ok();
    }
}

/// With these settings, or with none that differ from the default: `members(r#""publicRead":true"#)`
pub fn members(settings: &str) -> String {
    let comma = if settings.is_empty() { "" } else { "," };
    format!(r#"{{"$type":"com.atproto.memberspace.policy"{comma}{settings}}}"#)
}

/// Another key for each call.
pub fn any_key(curve: Curve) -> SecretKey {
    static KEYS: AtomicU64 = AtomicU64::new(1);
    let mut secret = [0x11; 32];
    secret[..8].copy_from_slice(&(KEYS.fetch_add(1, Ordering::Relaxed) | 1 << 40).to_be_bytes());
    SecretKey::from_bytes(curve, &secret).unwrap()
}

/// Somebody who reads a whole space.
pub struct Syncer {
    key: SecretKey,
    pub credential: String,
}

impl Syncer {
    /// With a credential that an account's server and the space's authority give it.
    #[track_caller]
    pub fn new(world: &World, space: &str, reader: &Person) -> Syncer {
        let delegation = reader.get(world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
        let key = any_key(Curve::P256);
        let body = format!(r#"{{"space":"{space}","credentialKey":"{}","delegationToken":"{delegation}"}}"#, key.public().to_did_key());
        Syncer { credential: world.ask(&Ask::post(AUTHORIZE, &body)).ok().at("credential"), key }
    }

    /// A request for the repository of `audience`, with all that it takes but a MAC.
    pub fn signed(&self, ask: Ask, audience: &str) -> Ask {
        let headers = sign_use(&self.key, &format!("Atproto-Space-Credential {}", self.credential), audience).unwrap();
        headers.iter().fold(ask, |ask, (name, value)| ask.header(name, value))
    }

    /// Asks for something of one writer's repository, and checks the MAC of the answer if there is one to check.
    pub fn read(&self, world: &World, nsid: &str, space: &str, writer: &str, more: &str) -> Reply {
        let ask = self.signed(Ask::get(nsid, &format!("space={space}&repo={writer}{more}")), writer);
        let profile = match nsid.rsplit('.').next().unwrap() {
            "getRecord" => Profile::Record,
            "getRepo" | "listRepoOps" | "getLatestCommit" => Profile::Commit,
            _ => return world.ask(&ask),
        };
        let once = any_key(Curve::P256);
        let (share, secret) = encapsulate(&kem_key(world, writer), &once).ok().unwrap();
        let reply = world.ask(&ask.header("Accept-Signature", &write_mac_request(profile, &share)));
        if reply.status == 200 {
            let header = |name: &str| reply.headers.get(name);
            let answer = MacAnswer { covered: header(profile.name()), input: header("signature-input"), signature: header("signature") };
            let is_right = match profile {
                Profile::Record => check_record_mac(&reply.at("uri"), &cbor::Cid::from_text(&reply.at("cid")).unwrap(), &answer, &share, &secret),
                Profile::Commit => check_commit_mac(&commit_of(&reply), &answer, &share, &secret),
            };
            assert!(is_right.is_ok(), "the MAC of {nsid} is wrong");
        }
        reply
    }
}

/// The account's key for MACs, as its document has it.
fn kem_key(world: &World, did: &str) -> String {
    let net = world.net.lock().unwrap();
    let operation = net.plc.get(did).and_then(|all| all.last()).expect("no document");
    operation.get("verificationMethods").and_then(|keys| keys.get("atproto_kem")).and_then(Json::text).expect("no KEM key").to_string()
}

/// The commit in an answer, be it JSON or a file.
pub fn commit_of(reply: &Reply) -> space::Commit {
    if reply.headers.get("content-type") == Some("application/vnd.dasl.star") {
        let mut reader = space::RepoReader::new();
        reader.push(&reply.body);
        reader.end();
        let Ok(space::RepoStep::Commit(commit)) = reader.next() else { panic!("no commit") };
        return commit;
    }
    let data = encoding::base64_decode(&reply.at("commit/data/$bytes")).unwrap();
    space::Commit {
        repo: syntax::Did::parse(&reply.at("commit/repo")).unwrap(),
        space: SpaceRef::parse(&reply.at("commit/space")).unwrap(),
        rev: syntax::Tid::parse(&reply.at("commit/rev")).unwrap(),
        data: data.try_into().unwrap(),
    }
}
