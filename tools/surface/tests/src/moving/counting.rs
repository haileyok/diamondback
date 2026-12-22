//! What goes through all that an account has: it lets others go first, and says what there was when it began.

use super::*;
use server::Step;

/// More than two strides go through these, and none has the same number of blocks as of nodes and records.
const RECORDS: usize = 41_000;

/// Runs it as far as it goes. After each stride somebody else does something.
fn run(world: &World, job: &mut server::Job, mut between: impl FnMut(usize)) -> (usize, Reply) {
    let mut reads = Reads::Cached;
    let mut strides = 0;
    loop {
        match job.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Again => {
                assert!(reads == Reads::Wait, "an event loop did a whole stride");
                strides += 1;
                between(strides);
            }
            // What the DID's document says
            Step::Fetch(question) => {
                let answer = world.net.lock().unwrap().answer(&question);
                job.fetched(question, answer);
                reads = Reads::Cached;
            }
            Step::Answer(response) => return (strides, crate::world::reply(response)),
            _ => panic!("it needs something"),
        }
    }
}

#[test]
fn a_status_of_many_records() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut records = notes(0..RECORDS);
    // The same record under more than one key, near each other and far away.
    for (from, to) in [(7, 8), (7, 40_000), (30_000, 100)] {
        let same = records[&format!("{NOTE}/{from:06}")].clone();
        records.insert(format!("{NOTE}/{to:06}"), same);
    }
    let theirs = Elsewhere::with(&alice.did, &records);
    done(alice.import(&world, &theirs.file()));
    let head = alice.head(&world);
    let ask = || Ask::get(STATUS, "").bearer(&alice.token).job();
    let (strides, before) = run(&world, &mut ask(), |_| ());
    assert!(strides >= 2, "{strides}");
    let before = before.ok();
    assert_eq!(before.at("indexedRecords"), RECORDS.to_string());
    assert_eq!(before.at("repoBlocks"), theirs.blocks().len().to_string());
    assert_eq!(before.at("repoCommit"), head.commit.to_text());

    // What changes meanwhile isn't in it, whether the walk has been there or not, and the next one has it.
    let mut fewer = records.clone();
    fewer.retain(|key, _| !key.contains("/00000") && !key.contains("/03999"));
    let theirs = Elsewhere::with(&alice.did, &fewer);
    let (_, during) = run(&world, &mut ask(), |stride| {
        if stride == 1 {
            done(alice.import(&world, &theirs.file()));
        }
    });
    assert_eq!(during.ok().text(), before.text());
    let after = alice.get(&world, STATUS, "").ok();
    assert_eq!(after.at("indexedRecords"), (RECORDS - 20).to_string());
    assert_eq!(after.at("repoBlocks"), theirs.blocks().len().to_string());

    // Whoever is taken down in the middle hears that.
    let mut job = ask();
    let (_, reply) = run(&world, &mut job, |stride| {
        if stride == 1 {
            world.ask(&order(&alice.did, DOWN)).ok();
        }
    });
    assert_eq!(reply.status, 401, "{}", reply.text());
}

/// 21,000 blobs, each named by one record, that are all there but for the last few.
#[test]
fn a_list_of_what_is_missing_among_many() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"there").bearer(&alice.token)).ok();
    let blobs: Vec<Cid> = (0..21_000u32).map(|i| blob_cid(&i.to_be_bytes())).collect();
    let records: Records = blobs.chunks(50).enumerate().map(|(i, some)| (format!("{NOTE}/{i:06}"), picture(some, None))).collect();
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let mut texts: Vec<String> = blobs.iter().map(Cid::to_text).collect();
    texts.sort();
    let missing = texts.split_off(20_990);
    let there = row(&world, alice.number, format!("f/{}", blob_cid(b"there").to_text()).as_bytes()).unwrap();
    put(&world, alice.number, texts.iter().map(|cid| (format!("f/{cid}").into_bytes(), Some(there.clone()))).collect());
    let ask = |query: &str| Ask::get(MISSING, query).bearer(&alice.token).job();
    let (strides, reply) = run(&world, &mut ask("limit=7"), |_| ());
    assert!(strides >= 1);
    let named = |reply: &Reply| -> Vec<String> {
        let text = reply.text();
        text.split(r#""cid":""#).skip(1).map(|rest| rest[..rest.find('"').unwrap()].to_string()).collect()
    };
    let reply = reply.ok();
    assert_eq!(named(&reply), missing[..7]);
    let (_, rest) = run(&world, &mut ask(&format!("limit=7&cursor={}", reply.at("cursor"))), |_| ());
    assert_eq!(named(&rest.ok()), missing[7..]);
    let status = run(&world, &mut Ask::get(STATUS, "").bearer(&alice.token).job(), |_| ());
    assert!(status.0 >= 2, "{}", status.0);
    let status = status.1.ok();
    // The first one that came is named by nobody.
    assert_eq!((status.at("expectedBlobs"), status.at("importedBlobs")), ("21000".into(), "20991".into()));
}
