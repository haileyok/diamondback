pub fn is_key(key: &[u8]) -> bool {
    let result = is_key_itself(key);
    spec::clause("key::is_key", || Some(result == spec::is_key(key)));
    result
}

fn is_key_byte(byte: u8) -> bool {
    let result = is_key_byte_itself(byte);
    spec::clause("key::is_key_byte", || Some(result == spec::is_key_byte(byte)));
    result
}

pub fn layer_of(key: &[u8]) -> u8 {
    let result = layer_of_itself(key);
    spec::clause("key::layer_of", || Some(result as usize == spec::layer(key)));
    result
}

fn leading_pairs(digest: &[u8; 32]) -> u8 {
    let result = leading_pairs_itself(digest);
    spec::clause("key::leading_pairs", || Some(result as usize == spec::leading_pairs(digest)));
    result
}

fn pairs_in(byte: u8) -> u8 {
    let result = pairs_in_itself(byte);
    spec::clause("key::pairs_in", || Some(result as usize == spec::leading_pairs(&[byte])));
    result
}

pub fn compare(left: &[u8], right: &[u8]) -> Ordering {
    let result = compare_itself(left, right);
    spec::clause("key::compare", || Some(result == left.cmp(right)));
    result
}

pub fn shared(left: &[u8], right: &[u8]) -> usize {
    let result = shared_itself(left, right);
    spec::clause("key::shared", || Some(result == spec::shared(left, right)));
    result
}

pub fn append(out: &mut Vec<u8>, bytes: &[u8]) {
    let old = if spec::on() { out.clone() } else { Vec::new() };
    append_itself(out, bytes);
    spec::clause("key::append", || Some(*out == [&old, bytes].concat()));
}
