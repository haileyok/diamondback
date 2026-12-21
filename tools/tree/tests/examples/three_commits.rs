//! Prints what the program sends for the three commits of crates/repo/specs/Lemmas/Account.antt, in hexadecimal: the CAR that `apply` makes
//! of each, and what its #commit event has before that CAR and after it. `Lemmas/Program.antt` has these bytes.
use curve::{Curve, SecretKey};
use repo::{Write, apply, commit_event};
use store::Head;
use syntax::{Datetime, Did, Tid};
use tests::Memory;

fn print(what: &str, bytes: &[u8]) {
    println!("{what} {}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
}

fn main() {
    let key: Vec<u8> = "0123456789abcdef".repeat(4).as_bytes().chunks(2).map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap()).collect();
    let key = SecretKey::from_bytes(Curve::K256, &key.try_into().unwrap()).unwrap();
    let did = Did::parse("did:web:example.com").unwrap();
    let (first, second) = (b"app.bsky.feed.post/first".to_vec(), b"app.bsky.feed.post/second".to_vec());
    let text = |it: &str| [b"\xa1\x64text", &[0x60 + it.len() as u8][..], it.as_bytes()].concat();
    let batches = [
        ("3mabcdefgh22a", 5000000001_u64, "2026-12-18T12:00:01.000Z", vec![Write::Create { key: first.clone(), record: text("hello") }]),
        ("3mabcdefgh22b", 5000000002, "2026-12-18T12:00:02.000Z", vec![Write::Update { key: first.clone(), record: text("hello again") }, Write::Create { key: second, record: text("more") }]),
        ("3mabcdefgh22c", 5000000005, "2026-12-18T12:00:03.000Z", vec![Write::Delete { key: first }]),
    ];
    let (mut blocks, mut head) = (Memory::default(), None);
    for (rev, seq, time, writes) in batches {
        let rev = Tid::parse(rev).unwrap();
        let it = apply(1, &did, head.as_ref(), &blocks, writes, &key, rev).ok().unwrap();
        let mut event = commit_event(&did, &it, &Datetime::parse(time).unwrap(), 0);
        event.bytes[event.seq_at..][..8].copy_from_slice(&seq.to_be_bytes());
        let at = event.bytes.windows(it.car.len()).position(|part| part == &it.car[..]).unwrap();
        print("car", &it.car);
        print("before", &event.bytes[..at]);
        print("after", &event.bytes[at + it.car.len()..]);
        for (_, block) in it.commit.new_nodes {
            blocks.add(block);
        }
        head = Some(Head { commit: it.commit.cid, rev, data: it.commit.data });
    }
}
