//! The lexicon crate against the reference's lex-schema and its PDS's `validateRecord`.
use cbor::Limits;
use json::*;
use lexicon::*;
use std::fs;

fn lines(name: &str) -> Vec<Vec<String>> {
    let path = format!("{}/{name}", std::env::var("VECTORS").expect("VECTORS names the folder vectors/data"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    text.lines().map(|line| line.split('\t').map(String::from).collect()).collect()
}

const WIDE: Limits = Limits { depth: 260, items: 1 << 19 };

fn read(text: &str) -> Json {
    parse(text.as_bytes(), &WIDE).unwrap_or_else(|e| panic!("{text}: {}", e.message(text.as_bytes())))
}

fn text(source: &str) -> String {
    let Json::Text(text) = read(source) else { panic!("{source}") };
    text
}

fn written(json: &Json) -> String {
    let mut out = Vec::new();
    write(json, &mut out);
    String::from_utf8(out).unwrap()
}

fn short(text: &str) -> String {
    text.chars().take(400).collect()
}

fn report(what: &str, wrong: &[String]) {
    assert!(wrong.is_empty(), "{} {what} are wrong\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}

#[test]
fn documents_load() {
    let folder = std::fs::read_dir(concat!(env!("VECTORS"), "/../../crates/lexicon/src/documents")).unwrap();
    let mut files: Vec<_> = folder.map(|file| file.unwrap().path()).collect();
    files.sort();
    // `builtin` names them one by one, so another file has to be named there.
    assert_eq!(files.len(), 4);
    let documents: Vec<String> = files.iter().map(|file| std::fs::read_to_string(file).unwrap()).collect();
    let lists: Vec<&str> = documents.iter().map(String::as_str).collect();
    let start = std::time::Instant::now();
    let lexicons = Lexicons::load(&lists).unwrap_or_else(|message| panic!("{message}"));
    println!("{} bytes of documents, read in {:?}", lists.concat().len(), start.elapsed());
    drop(lexicons);
    // The message names the document, which `builtin` panics with.
    for (bad, message) in [
        ("", "Unexpected end of JSON input"),
        ("{}", "expected a list of documents"),
        ("[{}]", "no text for id"),
        (r#"[{"id":"a.b.c"}]"#, "a.b.c: no defs"),
        (r#"[{"id":"a.b.c","defs":{"main":{"type":"x"}}}]"#, "a.b.c: unknown type x"),
        (r##"[{"id":"a.b.c","defs":{"main":{"type":"object","properties":{"a":{"type":"ref","ref":"#b"}}}}}]"##, "a.b.c: no definition of a.b.c#b"),
        (r#"[{"id":"a.b.c","defs":{"main":{"type":"string","format":"x"}}}]"#, "a.b.c: unknown format x"),
        (r#"[{"id":"a.b.c","defs":{"main":{"type":"array"}}}]"#, "a.b.c: an array without items"),
        // The reference's generator writes these values into its code as they are. Lexicons have only texts, numbers and booleans there.
        (r#"[{"id":"a.b.c","defs":{"main":{"type":"string","enum":["a",null]}}}]"#, "a.b.c: a value that is no text, number or boolean"),
        (r#"[{"id":"a.b.c","defs":{"main":{"type":"string","const":null}}}]"#, "a.b.c: a value that is no text, number or boolean"),
        (r#"[{"id":"a.b.c","defs":{}},{"id":"a.b.c","defs":{"main":{"type":"string"}}},{"id":"a.b.c","defs":{"main":{"type":"string"}}}]"#, "two definitions of a.b.c"),
    ] {
        assert_eq!(Lexicons::load(&[bad]).err().as_deref(), Some(message), "{bad}");
    }
    // What is in two lists counts as if it were in one.
    let one = r#"[{"id":"a.b.c","defs":{"main":{"type":"string"}}}]"#;
    assert_eq!(Lexicons::load(&[one, "[]", one]).err().as_deref(), Some("two definitions of a.b.c"));
}

#[test]
fn records() {
    let lexicons = Lexicons::builtin();
    let (mut wrong, mut valid, mut unknown, mut invalid) = (Vec::new(), 0, 0, 0);
    for line in lines("lexicon-records.tsv") {
        let record = read(&line[3]);
        let ours = match lexicons.validate_record(&line[0], &text(&line[1]), &record, &line[2]) {
            Validity::Valid => { valid += 1; "valid".into() }
            Validity::Unknown => { unknown += 1; "unknown".into() }
            Validity::Invalid(message) => { invalid += 1; message }
        };
        let theirs = without_halves(&line[4]);
        if ours != theirs {
            wrong.push(format!("{}\n   ours   {}\n   theirs {}", short(&line[3]), short(&ours), short(&theirs)));
        }
    }
    println!("records: {valid} valid, {unknown} unknown, {invalid} invalid with the same message, {} wrong", wrong.len());
    report("records", &wrong);
}

/// A message is a String here, so half of a pair would be U+FFFD. Messages have them escaped, so there are none.
fn without_halves(source: &str) -> String {
    match read(source) {
        Json::Text(text) => text,
        Json::Surrogates(bytes) => panic!("a message with half of a pair: {bytes:?}"),
        _ => panic!("{source}"),
    }
}

#[test]
fn parameters() {
    let lexicons = Lexicons::builtin();
    let (mut wrong, mut good, mut bad) = (Vec::new(), 0, 0);
    for line in lines("lexicon-params.tsv") {
        let Json::Array(pairs) = read(&line[1]) else { panic!() };
        let query: Vec<(String, String)> = pairs.iter().map(|pair| {
            let Json::Array(pair) = pair else { panic!() };
            (pair[0].text().unwrap().into(), pair[1].text().unwrap().into())
        }).collect();
        let (verdict, ours) = match lexicons.check_params(&line[0], &query) {
            Ok(params) => { good += 1; ("ok", written(&Json::Object(params))) }
            Err(message) => { bad += 1; ("no", message) }
        };
        let theirs = if line[2] == "ok" { line[3].clone() } else { text(&line[3]) };
        if verdict != line[2] || ours != theirs {
            wrong.push(format!("{} {}\n   ours   {verdict} {}\n   theirs {} {}", line[0], short(&line[1]), short(&ours), line[2], short(&theirs)));
        }
    }
    println!("queries: {good} with the same parameters, {bad} refused with the same message, {} wrong", wrong.len());
    report("queries", &wrong);
}

#[test]
fn inputs() {
    let lexicons = Lexicons::builtin();
    let (mut wrong, mut good, mut bad) = (Vec::new(), 0, 0);
    for line in lines("lexicon-inputs.tsv") {
        let body = read(&line[1]);
        let (verdict, ours) = match lexicons.check_input(&line[0], body) {
            Ok(body) => { good += 1; ("ok", written(&body)) }
            Err(message) => { bad += 1; ("no", message) }
        };
        let theirs = if line[2] == "ok" { line[3].clone() } else { text(&line[3]) };
        if verdict != line[2] || ours != theirs {
            wrong.push(format!("{} {}\n   ours   {verdict} {}\n   theirs {} {}", line[0], short(&line[1]), short(&ours), line[2], short(&theirs)));
        }
    }
    println!("bodies: {good} read as the same, {bad} refused with the same message, {} wrong", wrong.len());
    report("bodies", &wrong);
}

/// What our own lexicons don't have, or have only where the vectors don't meet it. The words are those of lex-schema's `validateInContext` for each.
#[test]
fn schemas_that_ours_have_not() {
    let list = |schema: &str| {
        format!(
            r##"[{{"id":"a.b.c","defs":{{"main":{{"type":"record","record":{{"type":"object","properties":{{"a":{schema}}}}}}},"token":{{"type":"token"}},"inner":{{"type":"record","record":{{"type":"object","properties":{{}}}}}}}}}}]"##
        )
    };
    let refs = r##"{"type":"union","closed":true,"refs":["##;
    for (schema, value, expected) in [
        (r##"{"type":"ref","ref":"#token"}"##, r#""a.b.c#token""#, ""),
        (r##"{"type":"ref","ref":"#token"}"##, r#""x""#, r#"Expected "a.b.c#token" (got "x") at $.a"#),
        (r##"{"type":"ref","ref":"#token"}"##, "1", "Expected token value type (got 1) at $.a"),
        (r##"{"type":"ref","ref":"#inner"}"##, r#"{"$type":"a.b.c#inner"}"#, ""),
        (r##"{"type":"ref","ref":"#inner"}"##, "{}", r#"Expected "a.b.c#inner" (got undefined) at $.a.$type"#),
        (&format!("{refs}]}}"), r#"{"$type":"x"}"#, r#"Expected never value type (got {"$type": ...}) at $.a"#),
        // One grapheme, and two units, which it gives if there are fewer of those already
        (r#"{"type":"string","minGraphemes":3}"#, "\"e\u{301}\"", "grapheme too small (minimum 3, got 2) at $.a"),
        (r#"{"type":"string","minGraphemes":2}"#, "\"e\u{301}\"", "grapheme too small (minimum 2, got 1) at $.a"),
        (r#"{"type":"integer","enum":[1]}"#, "1", ""),
        (r#"{"type":"integer","enum":[1]}"#, "1.5", "Expected 1 (got 1.5) at $.a"),
        (r#"{"type":"bytes","minLength":3,"maxLength":3}"#, r#"{"$bytes":"AAAA"}"#, ""),
        (r#"{"type":"bytes","minLength":4}"#, r#"{"$bytes":"AAAA"}"#, "bytes too small (minimum 4, got 3) at $.a"),
        (r#"{"type":"bytes","maxLength":2}"#, r#"{"$bytes":"AAAA"}"#, "bytes too big (maximum 2, got 3) at $.a"),
        (r#"{"type":"cid-link"}"#, r#"{"$link":"bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku"}"#, ""),
        (r#"{"type":"cid-link"}"#, r#""x""#, r#"Expected cid value type (got "x") at $.a"#),
    ] {
        let list = list(schema);
        let lexicons = Lexicons::load(&[&list]).unwrap_or_else(|message| panic!("{list}: {message}"));
        let ours = match lexicons.validate_record("a.b.c", "x", &read(&format!(r#"{{"$type":"a.b.c","a":{value}}}"#)), "$") {
            Validity::Valid => String::new(),
            Validity::Unknown => panic!(),
            Validity::Invalid(message) => String::from(message.strip_prefix("Invalid a.b.c record: ").unwrap()),
        };
        assert_eq!(ours, expected, "{schema} {value}");
    }
}

/// What a client can send in one body of a megabyte, made to be slow. In a debug build on a busy machine the slowest takes 20 to 160 ms, and
/// 5 to 8 s if the time for a language tag is quadratic.
#[test]
fn large_records_take_no_longer_than_their_size() {
    let lexicons = Lexicons::builtin();
    let tag = (0..160_000usize).fold(String::from("en"), |mut tag, i| {
        tag.push('-');
        let mut n = i;
        for _ in 0..5 {
            tag.push((b'a' + (n % 26) as u8) as char);
            n /= 26;
        }
        tag
    });
    let post = |members: &str| format!(r#"{{"$type":"app.bsky.feed.post","createdAt":"2024-01-01T00:00:00Z",{members}}}"#);
    let many = |each: &str, count: usize| vec![each; count].join(",");
    let bodies = [
        post(&format!(r#""text":"a","langs":["{tag}"]"#)),
        post(&format!(r#""text":"a","facets":[{}]"#, many(r#"{"index":{"byteStart":0,"byteEnd":1},"features":[]}"#, 18_000))),
        post(&format!(r#""text":"a","facets":[{{"index":{{"byteStart":0,"byteEnd":1}},"features":[{}]}}]"#, many(r#"{"$type":"x"}"#, 70_000))),
        post(&format!(r#""text":"a",{}"#, (0..80_000).map(|i| format!("\"k{i}\":0")).collect::<Vec<_>>().join(","))),
        post(&format!(r#""text":"a","embed":{{"$type":"app.bsky.embed.external","external":{{"uri":"https://a{}","title":"","description":""}}}}"#, "/%41".repeat(230_000))),
    ];
    let mut slowest = std::time::Duration::ZERO;
    for body in &bodies {
        let record = read(body);
        let start = std::time::Instant::now();
        let _ = lexicons.validate_record("app.bsky.feed.post", "3jzfcijpj2z2a", &record, "$.record");
        let taken = start.elapsed();
        assert!(taken.as_millis() < 1500, "{taken:?} for {}", short(body));
        slowest = slowest.max(taken);
    }
    println!("records of about a megabyte: at most {slowest:?}");
}

/// `maxLength` refuses long texts before their graphemes are counted, and the largest one that a lexicon has beside graphemes is 100,000. The
/// slowest text takes 10 to 21 ms in a debug build on a busy machine, and 7 s if flags are counted from the first one each time.
#[test]
fn long_texts_are_counted_once() {
    let mut slowest = std::time::Duration::ZERO;
    for part in ["\u{1f1e6}", "\u{915}\u{94d}", "\u{1f600}\u{200d}", "\u{301}", "\u{1100}", "\u{600}"] {
        let text = part.repeat(100_000 / part.len());
        let start = std::time::Instant::now();
        let count = count_graphemes(&text);
        let taken = start.elapsed();
        assert!(taken.as_millis() < 1000, "{taken:?} for {}, which has {count}", part.escape_unicode());
        slowest = slowest.max(taken);
    }
    println!("graphemes of 100,000 bytes: at most {slowest:?}");
}

#[test]
fn graphemes() {
    let mut wrong = Vec::new();
    let lines = lines("graphemes.tsv");
    for line in &lines {
        let text = text(&line[0]);
        let ours = count_graphemes(&text);
        if ours.to_string() != line[1] {
            wrong.push(format!("{} has {}, ours {ours}", text.escape_unicode(), line[1]));
        }
    }
    println!("graphemes: {} texts, {} wrong", lines.len(), wrong.len());
    report("texts", &wrong);
}

/// The tests that Unicode publishes with the rules, if GRAPHEME_BREAK_TEST names the file
#[test]
fn unicode_tests() {
    let Ok(path) = std::env::var("GRAPHEME_BREAK_TEST") else { return };
    let mut count = 0;
    for line in fs::read_to_string(path).unwrap().lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let text: String = line.split_whitespace().filter_map(|it| u32::from_str_radix(it, 16).ok()).map(|it| char::from_u32(it).unwrap()).collect();
        assert_eq!(count_graphemes(&text), line.matches('÷').count() - 1, "{line}");
        count += 1;
    }
    println!("GraphemeBreakTest.txt: {count} lines right");
}
