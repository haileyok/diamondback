use crate::spec;

#[test]
fn find() {
    for text in spec::texts(b"?a&", 5) {
        for from in 0..=text.len() {
            assert!(spec::is_first(b'?', &text, from, super::find(&text, from, b'?')), "bytes = {text:?}, from = {from}");
        }
    }
}

#[test]
fn split_target() {
    for text in spec::texts(b"?/a", 5) {
        let (path, query) = super::split_target(&text);
        assert!(path.start == 0 && spec::is_first(b'?', &text, 0, path.end), "path: target = {text:?}");
        assert!(path.end <= query.start && query.start <= path.end + 1 && query.end == text.len(), "query: target = {text:?}");
        assert!(path.end == text.len() || query.start == path.end + 1, "mark: target = {text:?}");
    }
}

#[test]
fn decode_percent() {
    for text in spec::texts(b"%a4+g", 6) {
        let mut out = b"xy".to_vec();
        let result = super::decode_percent(&text, &mut out);
        let is = if result { Some(&out[2..]) == spec::decode_percent(&text).as_deref() } else { spec::decode_percent(&text).is_none() };
        assert!(is && out.starts_with(b"xy"), "text = {text:?}, out.old = \"xy\"");
    }
}

#[test]
fn decode_query() {
    for text in spec::texts(b"%a4+g", 6) {
        let mut out = b"xy".to_vec();
        super::decode_query(&text, &mut out);
        assert!(out == [b"xy".as_slice(), &spec::decode_query(&text)].concat(), "text = {text:?}, out.old = \"xy\"");
    }
}

#[test]
fn next_pair() {
    for query in spec::texts(b"a=&b", 6) {
        for from in 0..=query.len() + 2 {
            let pairs = spec::pairs(query.get(from..).unwrap_or(&[]));
            let is = match super::next_pair(&query, from) {
                None => pairs.is_empty(),
                Some((name, value, next)) => {
                    from < next
                        && next <= query.len()
                        && pairs == [vec![(query[name.start..name.end].to_vec(), query[value.start..value.end].to_vec())], spec::pairs(&query[next..])].concat()
                }
            };
            assert!(is, "query = {query:?}, from = {from}");
        }
    }
}
