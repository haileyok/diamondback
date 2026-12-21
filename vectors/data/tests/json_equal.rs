//! `Json`'s own `==` and `clone` against derived ones. The type had those before, and no answer may change.
//!
//! `Derived` is the same type with rustc's `PartialEq`, and `shown` writes a document so that no two have one text. Neither uses
//! anything of the crate but the names of the variants.
use cbor::Limits;
use json::{Json, parse};

#[derive(PartialEq)]
enum Derived {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    Surrogates(Vec<u8>),
    Array(Vec<Derived>),
    Object(Vec<(String, Derived)>),
}

fn derived(json: &Json) -> Derived {
    match json {
        Json::Null => Derived::Null,
        Json::Bool(it) => Derived::Bool(*it),
        Json::Number(it) => Derived::Number(it.to_string()),
        Json::Text(it) => Derived::Text(it.to_string()),
        Json::Surrogates(it) => Derived::Surrogates(it.to_vec()),
        Json::Array(them) => Derived::Array(them.iter().map(derived).collect()),
        Json::Object(them) => Derived::Object(them.iter().map(|it| (it.0.to_string(), derived(&it.1))).collect()),
    }
}

/// Each part with its kind and its length before it, so that two documents have the same text only if they are the same.
fn show(json: &Json, out: &mut Vec<u8>) {
    let mut part = |kind: char, length: usize, bytes: &[u8]| {
        out.extend_from_slice(format!("{kind}{length}:").as_bytes());
        out.extend_from_slice(bytes);
    };
    match json {
        Json::Null => part('n', 0, b""),
        Json::Bool(it) => part('b', *it as usize, b""),
        Json::Number(it) => part('d', it.len(), it.as_bytes()),
        Json::Text(it) => part('t', it.len(), it.as_bytes()),
        Json::Surrogates(it) => part('s', it.len(), it),
        Json::Array(them) => {
            part('a', them.len(), b"");
            for it in them {
                show(it, out);
            }
        }
        Json::Object(them) => {
            part('o', them.len(), b"");
            for (key, it) in them {
                out.extend_from_slice(format!("k{}:{key}", key.len()).as_bytes());
                show(it, out);
            }
        }
    }
}

fn shown(json: &Json) -> Vec<u8> {
    let mut out = Vec::new();
    show(json, &mut out);
    out
}

/// A document in all three forms
struct Both {
    json: Json,
    derived: Derived,
    shown: Vec<u8>,
}

fn both(json: Json) -> Both {
    Both { derived: derived(&json), shown: shown(&json), json }
}

/// Asks `==` both ways, and `!=`, and holds the answer against the two others.
fn is_same(one: &Both, other: &Both) -> bool {
    let answer = one.json == other.json;
    assert_eq!(answer, other.json == one.json);
    assert_eq!(answer, !(one.json != other.json));
    assert_eq!(answer, one.derived == other.derived);
    assert_eq!(answer, one.shown == other.shown);
    answer
}

/// How many of all pairs are equal, and how many aren't
fn compare(them: &[Both]) -> (u64, u64) {
    let (mut equal, mut different) = (0, 0);
    for (i, one) in them.iter().enumerate() {
        for other in &them[i..] {
            if is_same(one, other) { equal += 1 } else { different += 1 }
        }
    }
    (equal, different)
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn documents() -> Vec<Json> {
    let mut found = Vec::new();
    for (name, column) in [("json-parse.tsv", 1), ("json-strict.tsv", 0), ("json-bodies.tsv", 2), ("json-gaps.tsv", 1)] {
        let text = std::fs::read_to_string(std::env::var("VECTORS").unwrap() + "/" + name).unwrap();
        for line in text.lines() {
            let source = line.split('\t').nth(column).unwrap();
            let source = match source.strip_prefix("zeros-") {
                Some(count) => format!("[{}0]", "0,".repeat(count.parse::<usize>().unwrap() - 1)).into_bytes(),
                None => unhex(source),
            };
            if let Ok(json) = parse(&source, &Limits { depth: 1000, items: 1 << 20 }) {
                found.push(json);
            }
        }
    }
    found
}

/// Documents that differ from this one in one place: a thing less, one more, or another one. A few come out as the same.
fn changed(json: &Json) -> Vec<Json> {
    let mut all = vec![Json::Null, Json::Array(vec![json.clone()]), Json::Object(vec![("".into(), json.clone())])];
    match json {
        Json::Null => {}
        Json::Bool(it) => all.push(Json::Bool(!it)),
        Json::Number(it) | Json::Text(it) => {
            all.extend([Json::Number(it.clone()), Json::Text(it.clone()), Json::Surrogates(it.clone().into_bytes())]);
            all.extend([Json::Number(format!("{it}0")), Json::Text(format!("{it}0")), Json::Text(format!("0{it}"))]);
            all.push(Json::Text(it.chars().skip(1).collect()));
            all.push(Json::Text(it.chars().rev().collect()));
        }
        Json::Surrogates(it) => {
            for place in 0..it.len() {
                let mut other = it.clone();
                other[place] ^= 1;
                all.push(Json::Surrogates(other));
            }
            all.push(Json::Surrogates(it[1..].to_vec()));
        }
        Json::Array(them) => {
            for place in 0..them.len() {
                let mut other = them.clone();
                other.remove(place);
                all.push(Json::Array(other));
                let mut other = them.clone();
                other.swap(0, place);
                all.push(Json::Array(other));
                for value in changed(&them[place]) {
                    let mut other = them.clone();
                    other[place] = value;
                    all.push(Json::Array(other));
                }
            }
            all.push(Json::Array(them.iter().chain([&Json::Null]).cloned().collect()));
            all.push(Json::Object(them.iter().map(|it| ("".into(), it.clone())).collect()));
        }
        Json::Object(them) => {
            for place in 0..them.len() {
                let mut other = them.clone();
                other.remove(place);
                all.push(Json::Object(other));
                let mut other = them.clone();
                other.swap(0, place);
                all.push(Json::Object(other));
                let mut other = them.clone();
                other[place].0.push('a');
                all.push(Json::Object(other));
                for value in changed(&them[place].1) {
                    let mut other = them.clone();
                    other[place].1 = value;
                    all.push(Json::Object(other));
                }
            }
            all.push(Json::Object(them.iter().chain([&("".into(), Json::Null)]).cloned().collect()));
            all.push(Json::Array(them.iter().map(|it| it.1.clone()).collect()));
        }
    }
    all
}

#[test]
fn every_pair_of_the_vectors() {
    let them: Vec<Both> = documents().into_iter().map(both).collect();
    let (equal, different) = compare(&them);
    println!("{} documents of the vectors: {equal} pairs are equal, {different} aren't", them.len());
    assert!(them.len() > 3000 && equal > them.len() as u64 && different > 1_000_000);
}

#[test]
fn every_pair_of_small_ones() {
    let leaves = || {
        let texts = ["", "a", "b", "1", "1.0"];
        let mut all = vec![Json::Null, Json::Bool(false), Json::Bool(true), Json::Array(vec![]), Json::Object(vec![])];
        all.extend(texts.iter().map(|it| Json::Text(it.to_string())));
        all.extend(texts.iter().map(|it| Json::Number(it.to_string())));
        all.extend(texts.iter().map(|it| Json::Surrogates(it.as_bytes().to_vec())));
        all
    };
    let mut all = leaves();
    for one in leaves() {
        all.push(Json::Array(vec![one.clone()]));
        all.push(Json::Object(vec![("a".into(), one.clone())]));
        all.push(Json::Object(vec![("".into(), one.clone())]));
        for other in leaves() {
            all.push(Json::Array(vec![one.clone(), other.clone()]));
            all.push(Json::Object(vec![("a".into(), one.clone()), ("a".into(), other.clone())]));
            all.push(Json::Object(vec![("a".into(), one.clone()), ("b".into(), other.clone())]));
            all.push(Json::Object(vec![("b".into(), one.clone()), ("a".into(), other.clone())]));
        }
    }
    let them: Vec<Both> = all.into_iter().map(both).collect();
    let (equal, different) = compare(&them);
    println!("{} small documents: {equal} pairs are equal, {different} aren't", them.len());
    // They all differ, so each is equal to itself only.
    assert_eq!(equal, them.len() as u64);
}

/// A document against all that differs from it in one place, where an early or a late difference could be missed
#[test]
fn a_change_at_any_place() {
    let (mut equal, mut different, mut from) = (0, 0, 0);
    for json in documents() {
        if shown(&json).len() > 400 {
            continue;
        }
        from += 1;
        let one = both(json);
        for other in changed(&one.json).into_iter().map(both) {
            if is_same(&one, &other) { equal += 1 } else { different += 1 }
        }
    }
    println!("{from} documents with their changes: {equal} are the same after all, {different} aren't");
    assert!(from > 2000 && different > 10 * from);
}

#[test]
fn a_clone_is_the_same() {
    let mut count = 0;
    for json in documents() {
        let copy = json.clone();
        assert!(shown(&json) == shown(&copy) && derived(&json) == derived(&copy) && json == copy);
        count += 1;
    }
    println!("{count} clones");
}
