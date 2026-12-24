//! New DIDs, against those that the reference's PLC library makes of the same keys (vectors/genesis.json, by genesis.mjs).

use super::steps::{check_operation, cid_of, text};
use crate::world::{World, dig, encoded};
use curve::{Curve, SecretKey};
use json::Json;
use server::{Genesis, Writer};

fn key(case: &Json, name: &str, curve: Curve) -> SecretKey {
    let hex = text(case, name);
    let mut secret = [0u8; 32];
    for (at, byte) in secret.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * at..2 * at + 2], 16).unwrap();
    }
    SecretKey::from_bytes(curve, &secret).unwrap()
}

#[test]
fn a_did_and_its_operation_are_the_references() {
    let Ok(Json::Array(cases)) = json::parse(include_bytes!("../../vectors/genesis.json"), &cbor::Limits::RECORD) else {
        panic!("no vectors")
    };
    assert_eq!(cases.len(), 24);
    for case in &cases {
        let maybe = |name: &str| dig(case, name).and_then(|it| it.text().map(str::to_string));
        let world = World::with(|config| {
            config.rotation_key = key(case, "rotation", Curve::K256);
            config.recovery_key = maybe("recovery");
            config.url = text(case, "pds");
        });
        let writer = Writer::of(&world.server.config).unwrap();
        let signing = key(case, "signing", Curve::K256).public();
        let kem = key(case, "kem", Curve::P256).public();
        let genesis = Genesis::new(writer, &text(case, "handle"), &[], &signing, &kem, maybe("own").as_deref());
        assert_eq!(genesis.did(), text(case, "did"));

        let question = genesis.question(writer);
        assert_eq!(question.url, format!("https://plc.test/{}", genesis.did().replace(':', "%3A")));
        let Ok(operation) = json::parse(&question.body, &cbor::Limits::RECORD) else { panic!("not JSON") };
        // The members' order says nothing.
        let bytes = |operation| json::to_value(operation).ok().map(|value| encoded(&value));
        assert!(bytes(&operation) == bytes(&dig(case, "operation").unwrap()));
        assert_eq!(cid_of(&operation), text(case, "cid"));

        // The checks that other tests rely on take what the reference makes.
        check_operation(genesis.did(), &[], &operation);
        check_operation(genesis.did(), &[operation], &dig(case, "tombstone").unwrap());
    }
}
