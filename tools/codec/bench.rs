//! How long the codec takes on what a write and a read do. See check.sh.

use std::hint::black_box;
use std::time::Instant;

use cbor::{Cid, Codec, Cursor, Item, Limits, Value, decode, encode, map};

fn time(what: &str, bytes: usize, mut work: impl FnMut()) {
    let mut best = f64::MAX;
    for _ in 0..20 {
        let start = Instant::now();
        for _ in 0..2000 {
            work();
        }
        best = best.min(start.elapsed().as_nanos() as f64 / 2000.0);
    }
    println!("{what:32} {best:8.0} ns  {:6.0} MB/s", bytes as f64 * 1000.0 / best);
}

fn walk(cursor: &mut Cursor<'_>) -> usize {
    match cursor.next().unwrap() {
        Item::Array(count) => (0..count).map(|_| walk(cursor)).sum(),
        Item::Map(count) => (0..2 * count).map(|_| walk(cursor)).sum(),
        Item::Text(it) => it.len(),
        _ => 1,
    }
}

fn main() {
    let cid = Cid::of(Codec::Raw, b"x");
    let text = |it: &str| Value::Text(it.to_string());
    let reference = || {
        map(vec![
            ("uri".into(), text("at://did:plc:z72i7hdynmk6r22z27h6tvur/app.bsky.feed.post/3l6oveex3ii2l")),
            ("cid".into(), text(&cid.to_text())),
        ])
        .unwrap()
    };
    let post = map(vec![
        ("$type".into(), text("app.bsky.feed.post")),
        ("text".into(), text(&"What a lovely day to write a codec, isn't it? ".repeat(4))),
        ("createdAt".into(), text("2026-12-18T12:00:00.000Z")),
        ("langs".into(), Value::Array(vec![text("en")])),
        ("reply".into(), map(vec![("root".into(), reference()), ("parent".into(), reference())]).unwrap()),
        ("embed".into(), map(vec![("image".into(), Value::Link(cid)), ("size".into(), Value::Int(123456))]).unwrap()),
    ])
    .unwrap();
    let mut bytes = Vec::new();
    encode(&post, &mut bytes);
    let mut out = Vec::with_capacity(4096);
    println!("a post of {} bytes", bytes.len());
    time("encode", bytes.len(), || {
        out.clear();
        encode(black_box(&post), &mut out);
    });
    time("decode", bytes.len(), || drop(black_box(decode(black_box(&bytes), &Limits::RECORD))));
    time("walk with a Cursor", bytes.len(), || {
        black_box(walk(&mut Cursor::new(black_box(&bytes))));
    });
    time("Cid::of", bytes.len(), || {
        black_box(Cid::of(Codec::DagCbor, black_box(&bytes)));
    });
    time("Cid::to_text", 36, || {
        black_box(black_box(&cid).to_text());
    });
    let name = cid.to_text();
    time("Cid::from_text", 59, || {
        black_box(Cid::from_text(black_box(&name)));
    });
    time("car::write_block", bytes.len(), || {
        out.clear();
        car::write_block(black_box(&cid), black_box(&bytes), &mut out);
    });
}
