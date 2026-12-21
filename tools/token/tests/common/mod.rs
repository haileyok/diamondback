use cbor::Limits;
use json::Json;

/// The lines of a file of vectors/token, whose fields are hex but for the words in them.
pub fn lines(name: &str) -> Vec<Vec<String>> {
    let path = format!("{}/{name}.txt", std::env::var("VECTORS").unwrap());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    text.lines().filter(|line| !line.starts_with('#')).map(|line| line.split(' ').map(String::from).collect()).collect()
}

pub fn bytes(field: &str) -> Vec<u8> {
    if field == "-" {
        return Vec::new();
    }
    (0..field.len()).step_by(2).map(|i| u8::from_str_radix(&field[i..i + 2], 16).unwrap()).collect()
}

pub fn text(field: &str) -> String {
    String::from_utf8(bytes(field)).unwrap()
}

pub fn hex(bytes: &[u8]) -> String {
    if bytes.is_empty() { "-".into() } else { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
}

pub fn parsed(text: &str) -> Json {
    match json::parse(text.as_bytes(), &Limits { depth: 100, items: 100_000 }) {
        Ok(json) => json,
        Err(error) => panic!("{text}: {}", error.message(text.as_bytes())),
    }
}

pub fn written(json: &Json) -> String {
    let mut out = Vec::new();
    json::write(json, &mut out);
    String::from_utf8(out).unwrap()
}

/// Numbers that look random and are the same in each run (SplitMix64).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}
