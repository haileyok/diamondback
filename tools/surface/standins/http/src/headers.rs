#[derive(Clone)]
pub struct Headers(pub(crate) Vec<(String, Vec<u8>)>);

impl Headers {
    pub fn new() -> Headers {
        Headers(Vec::new())
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn at(&self, index: usize) -> (&[u8], &[u8]) {
        (self.0[index].0.as_bytes(), &self.0[index].1)
    }
    pub fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.0.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_slice())
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        std::str::from_utf8(self.bytes(name)?).ok()
    }
    pub fn count(&self, name: &str) -> usize {
        self.0.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name)).count()
    }
    pub fn add(&mut self, name: &str, value: &str) -> bool {
        self.add_bytes(name.as_bytes(), value.as_bytes())
    }
    pub fn add_bytes(&mut self, name: &[u8], value: &[u8]) -> bool {
        if name.is_empty() || name.iter().any(|b| *b <= b' ' || *b >= 0x7f || *b == b':') || value.iter().any(|b| *b < b' ' && *b != b'\t') {
            return false;
        }
        self.0.push((String::from_utf8_lossy(name).into_owned(), value.trim_ascii().to_vec()));
        true
    }
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        self.remove(name);
        self.add(name, value)
    }
    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
    }
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        for (name, value) in &self.0 {
            let framing = ["connection", "transfer-encoding", "content-length", "upgrade", "keep-alive"];
            if !framing.contains(&name.to_ascii_lowercase().as_str()) {
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(b": ");
                out.extend_from_slice(value);
                out.extend_from_slice(b"\r\n");
            }
        }
    }
}
