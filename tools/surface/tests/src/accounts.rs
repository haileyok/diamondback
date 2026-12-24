//! Accounts, sessions, credentials and identity.

mod admin;
mod agents;
mod after;
mod apps;
mod appview;
mod credentials;
mod deletion;
pub mod directory;
mod driver;
mod genesis;
mod held;
mod identities;
mod identity;
mod invites;
mod limits;
pub mod mails;
pub mod networks;
mod operator;
mod orphans;
mod preferences;
pub mod proxy;
mod races;
mod rescue;
mod rules;
pub mod service;
pub mod sessions;
mod signup;
pub mod status;
pub mod steps;
mod stolen;
mod strangers;
mod warnings;

use crate::world::{Ask, World};

#[test]
fn a_new_account_has_a_did_and_a_session() {
    let world = World::new();
    let made = world.account("alice");
    let did = made.at("did");
    assert!(did.starts_with("did:plc:"));
    assert_eq!(made.at("handle"), "alice.pds.test");
    assert_eq!(made.at("didDoc/id"), did);
    assert_eq!(world.net.lock().unwrap().operations(&did), "plc_operation");
    let kinds: Vec<String> = world.events().into_iter().map(|event| event.0).collect();
    assert_eq!(kinds, ["#identity", "#account", "#commit", "#sync"]);

    let session = world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"))).ok();
    assert_eq!(session.at("did"), did);
    assert_eq!(session.at("active"), "true");
}
