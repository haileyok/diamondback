//! A stand-in for YubiCloud, and keys that type codes which it can read, as https://developers.yubico.com/OTP/OTPs_Explained.html has them. It checks the signature of a question, and can lie in its answer.

use encoding::{base64_decode, base64_encode};
use hash::hmac_sha1;
use server::Failure;
use std::collections::BTreeMap;

const MODHEX: &[u8] = b"cbdefghijklnrtuv";
pub const ID: &str = "87";
pub const SECRET: &[u8] = b"twenty bytes of ours";
const PLACE: &str = "https://api.yubico.com/wsapi/2.0/verify?";

/// A key that somebody has in their hand.
#[derive(Clone)]
pub struct Key {
    /// The first 12 letters of its codes.
    pub id: String,
    secret: [u8; 16],
    private: [u8; 6],
    /// How often it was plugged in, and touched since.
    pub counters: (u16, u8),
}

impl Key {
    pub fn new(number: u8) -> Key {
        Key { id: modhex(&[0, 0, 0, 0, 0, number]), secret: [number ^ 0x5a; 16], private: [number; 6], counters: (1, 0) }
    }

    pub fn touch(&mut self) -> String {
        self.counters.1 += 1;
        let mut block = [0; 16];
        block[..6].copy_from_slice(&self.private);
        block[6..8].copy_from_slice(&self.counters.0.to_le_bytes());
        block[11] = self.counters.1;
        let sum = !crc(&block[..14]);
        block[14..].copy_from_slice(&sum.to_le_bytes());
        self.id.clone() + &modhex(&aes(&self.secret, block, true))
    }
}

/// How an answer isn't what it should be.
#[derive(Clone, PartialEq, Debug)]
pub enum Lie {
    /// Signed with another secret.
    Forged,
    Unsigned,
    /// It is about another nonce or code, or doesn't say about which.
    Nonce,
    NoNonce,
    Code,
    /// The whole answer to the last question that was right.
    Last,
    /// None comes, or not in time.
    Silence,
    /// Another status of HTTP's.
    Broken,
    /// It is signed, and says this.
    Says(&'static str),
    /// It says of each code that it is new. What the code has in it stays right.
    AllNew,
}

#[derive(Default)]
pub struct Cloud {
    keys: BTreeMap<String, Key>,
    /// The counters of the last code of each, and its nonce.
    seen: BTreeMap<String, ((u16, u8), String)>,
    pub lie: Option<Lie>,
    last: Option<String>,
    /// How many questions came that were signed rightly.
    pub asked: usize,
}

impl Cloud {
    /// From then on Yubico knows this key.
    pub fn knows(&mut self, key: &Key) {
        self.keys.insert(key.id.clone(), key.clone());
    }

    /// `None`: that isn't a question for this one.
    pub fn answer(&mut self, url: &str) -> Option<Result<(u16, String), Failure>> {
        let query = url.strip_prefix(PLACE)?;
        let pairs: BTreeMap<String, String> = query.split('&').map(|pair| pair.split_once('=').unwrap()).map(|(name, value)| (name.into(), unescaped(value))).collect();
        assert_eq!(pairs.keys().map(String::as_str).collect::<Vec<_>>(), ["h", "id", "nonce", "otp", "timestamp"]);
        let text: Vec<String> = pairs.iter().filter(|pair| pair.0 != "h").map(|(name, value)| format!("{name}={value}")).collect();
        assert_eq!((pairs["id"].as_str(), base64_decode(&pairs["h"]).unwrap()), (ID, hmac_sha1(SECRET, text.join("&").as_bytes()).to_vec()));
        let (otp, nonce) = (&pairs["otp"], &pairs["nonce"]);
        assert!((16..=40).contains(&nonce.len()) && nonce.bytes().all(|letter| letter.is_ascii_alphanumeric()));
        self.asked += 1;

        let (mut status, counters) = self.look(otp, nonce);
        let (mut said_otp, mut said_nonce) = (Some(otp.clone()), Some(nonce.clone()));
        let mut secret = SECRET;
        match &self.lie {
            Some(Lie::Silence) => return Some(Err(Failure::Other)),
            Some(Lie::Broken) => return Some(Ok((502, String::new()))),
            Some(Lie::Last) => return Some(Ok((200, self.last.clone().expect("none was right yet")))),
            Some(Lie::Forged) => secret = b"some other secret...",
            Some(Lie::Nonce) => said_nonce = Some("0123456789abcdef".into()),
            Some(Lie::NoNonce) => said_nonce = None,
            Some(Lie::Code) => said_otp = Some(modhex(&[7; 22])),
            Some(Lie::Says(other)) => status = other,
            Some(Lie::AllNew) if counters.is_some() => status = "OK",
            _ => {}
        }
        let mut said = vec![("t", "2026-12-23T10:00:00Z0123".to_string()), ("status", status.to_string())];
        // As the real one: it doesn't repeat a code that it can't read.
        if status != "BAD_OTP" {
            said.extend(said_otp.map(|otp| ("otp", otp)));
            said.extend(said_nonce.map(|nonce| ("nonce", nonce)));
        }
        if let (Some((plugged, touched)), "OK") = (counters, status) {
            said.extend([("timestamp", "4711".to_string()), ("sessioncounter", plugged.to_string()), ("sessionuse", touched.to_string()), ("sl", "100".to_string())]);
        }
        let lines: Vec<String> = said.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let mut sorted = lines.clone();
        sorted.sort();
        // `base64_encode` leaves out the `=` at the end.
        let h = format!("h={}=\r\n", base64_encode(&hmac_sha1(secret, sorted.join("&").as_bytes())));
        let answer = format!("{}{}\r\n\r\n", if self.lie == Some(Lie::Unsigned) { "" } else { &h }, lines.join("\r\n"));
        if self.lie.is_none() && status == "OK" {
            self.last = Some(answer.clone());
        }
        Some(Ok((200, answer)))
    }

    fn look(&mut self, otp: &str, nonce: &str) -> (&'static str, Option<(u16, u8)>) {
        let bytes: Vec<u8> = otp.bytes().map(|letter| MODHEX.iter().position(|one| *one == letter).unwrap() as u8).collect();
        let bytes: Vec<u8> = bytes.chunks(2).map(|two| two[0] << 4 | two[1]).collect();
        let Some(key) = self.keys.get(&otp[..12]) else { return ("BAD_OTP", None) };
        let block = aes(&key.secret, bytes[6..].try_into().unwrap(), false);
        if crc(&block) != 0xf0b8 || block[..6] != key.private {
            return ("BAD_OTP", None);
        }
        let counters = (u16::from_le_bytes([block[6], block[7]]), block[11]);
        match self.seen.get(&key.id) {
            Some((last, before)) if *last == counters && before == nonce => return ("REPLAYED_REQUEST", Some(counters)),
            Some((last, _)) if *last >= counters => return ("REPLAYED_OTP", Some(counters)),
            _ => {}
        }
        self.seen.insert(key.id.clone(), (counters, nonce.to_string()));
        ("OK", Some(counters))
    }
}

fn unescaped(text: &str) -> String {
    text.replace("%2B", "+").replace("%2F", "/").replace("%3D", "=")
}

fn modhex(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|byte| [MODHEX[(byte >> 4) as usize] as char, MODHEX[(byte & 15) as usize] as char]).collect()
}

fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xffff, |sum, byte| (0..8).fold(sum ^ *byte as u16, |sum, _| sum >> 1 ^ if sum & 1 == 1 { 0x8408 } else { 0 }))
}

// ---- AES-128 of one block (FIPS 197), for these keys alone

fn twice(byte: u8) -> u8 {
    byte << 1 ^ if byte & 0x80 != 0 { 0x1b } else { 0 }
}

fn times(byte: u8, factor: u8) -> u8 {
    (0..8).fold((0, byte), |(sum, power), bit| (if factor >> bit & 1 == 1 { sum ^ power } else { sum }, twice(power))).0
}

fn boxes() -> ([u8; 256], [u8; 256]) {
    let (mut forth, mut back) = ([0; 256], [0; 256]);
    for byte in 0..=255u8 {
        let inverse = (1..=255u8).find(|other| times(byte, *other) == 1).unwrap_or(0);
        let mixed = (0..5).fold(0x63, |sum, by| sum ^ inverse.rotate_left(by));
        (forth[byte as usize], back[mixed as usize]) = (mixed, byte);
    }
    (forth, back)
}

fn aes(key: &[u8; 16], block: [u8; 16], is_forth: bool) -> [u8; 16] {
    let (forth, back) = boxes();
    let mut keys = vec![*key];
    let mut power = 1;
    for _ in 0..10 {
        let last = *keys.last().unwrap();
        let mut next = last;
        for at in 0..16 {
            let before = if at < 4 { forth[last[12 + (at + 1) % 4] as usize] ^ if at == 0 { power } else { 0 } } else { next[at - 4] };
            next[at] = last[at] ^ before;
        }
        power = twice(power);
        keys.push(next);
    }
    let add = |state: &mut [u8; 16], key: &[u8; 16]| state.iter_mut().zip(key).for_each(|(one, other)| *one ^= other);
    let mix = |state: &[u8; 16], by: [u8; 4]| -> [u8; 16] { std::array::from_fn(|at| (0..4).fold(0, |sum, other| sum ^ times(state[at / 4 * 4 + other], by[(4 + other - at % 4) % 4]))) };
    let mut state = block;
    if is_forth {
        add(&mut state, &keys[0]);
        for round in 1..=10 {
            let old = state;
            state = std::array::from_fn(|at| forth[old[(at + 4 * (at % 4)) % 16] as usize]);
            if round < 10 {
                state = mix(&state, [2, 3, 1, 1]);
            }
            add(&mut state, &keys[round]);
        }
    } else {
        for round in (1..=10).rev() {
            add(&mut state, &keys[round]);
            if round < 10 {
                state = mix(&state, [14, 11, 13, 9]);
            }
            let old = state;
            state = std::array::from_fn(|at| back[old[(at + 16 - 4 * (at % 4)) % 16] as usize]);
        }
        add(&mut state, &keys[0]);
    }
    state
}

#[test]
fn it_reads_what_a_key_types() {
    // FIPS 197, appendix C.1
    let (key, plain) = (std::array::from_fn(|at| at as u8), std::array::from_fn(|at| (at * 0x11) as u8));
    let sealed = [0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a];
    assert_eq!((aes(&key, plain, true), aes(&key, sealed, false)), (sealed, plain));
    let (mut cloud, mut key) = (Cloud::default(), Key::new(1));
    cloud.knows(&key);
    let (first, second) = (key.touch(), key.touch());
    assert_eq!((cloud.look(&second, "a").0, cloud.look(&second, "a").0, cloud.look(&second, "b").0, cloud.look(&first, "c").0), ("OK", "REPLAYED_REQUEST", "REPLAYED_OTP", "REPLAYED_OTP"));
    assert_eq!((cloud.look(&(first[..43].to_string() + "c"), "a").0, cloud.look(&Key::new(2).touch(), "a").0), ("BAD_OTP", "BAD_OTP"));
}
