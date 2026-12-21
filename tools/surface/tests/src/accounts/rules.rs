//! Handles, record keys and email addresses that nobody can have, against what the reference's own code says. The vectors
//! are vectors/accounts.txt, and vectors/accounts.mjs, which made them, has the same generators as this file.

#[path = "../../../../../crates/server/src/email.rt"]
mod email;
#[path = "../../../../../crates/server/src/handle/slurs.rt"]
mod slurs;


/// xorshift32
struct Chance(u32);

impl Chance {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % below
    }
}

const SHAPES: [&str; 6] = [
    "c h/H 1/i/I/l n/N k s/S/~",
    "c o/O/0 o/O/0 n/N s/S/~",
    "f a/A/4/@ g/G g/G/~ o/0/e/E/3/i/I/1/l/~ t/T/~ t/~ r/R/~ y/ie/1E/l3/~ s/~",
    "k i/I/1/l/y/Y k e/E/3 r/R/~ y/ie/i3/~ s/ss/S/~",
    "n/N i/I/1/l/o/O/a/A/4 g/q/G g/q/G let/l3t/er/e/a/A/nog/n0q/a4/4/~ r/R/~ s/~",
    "t/T r/R a/A/4 a/4/aaa/~ n/N n/N/~ ie/l3/y/Y/er/3R s/S/~",
];
const JUNK: &str = "a b c e g i n o r s t x K 0 1 4 9 @ - . _ : ~ -- ._";

fn slur(chance: &mut Chance) -> String {
    let junk: Vec<&str> = JUNK.split(' ').collect();
    let mut out = String::new();
    if chance.next(3) == 0 {
        out += junk[chance.next(junk.len())];
    }
    for place in SHAPES[chance.next(SHAPES.len())].split(' ') {
        let pieces: Vec<&str> = place.split('/').collect();
        let piece = pieces[chance.next(pieces.len())];
        match chance.next(40) {
            0 => out += junk[chance.next(junk.len())],
            1 => out += &piece.repeat(2),
            2 => {
                out += piece;
                out += ["-", ".", "_"][chance.next(3)];
            }
            _ if piece != "~" => out += piece,
            _ => {}
        }
    }
    if chance.next(3) == 0 {
        out += junk[chance.next(junk.len())];
    }
    out
}

fn text(chance: &mut Chance, pieces: &[String], most: usize) -> String {
    let count = 1 + chance.next(most);
    let mut out = String::new();
    for _ in 0..count {
        let among = if chance.next(4) == 0 { pieces.len() } else { 8 };
        out += &pieces[chance.next(among)];
    }
    out
}

fn owned(pieces: &[&str]) -> Vec<String> {
    pieces.iter().map(|piece| piece.to_string()).collect()
}

fn local() -> Vec<String> {
    let mut all = owned(&["a", "b", "Cd", "9", ".", "_", "+", "'", "..", "-", "\"", "`{!", " ", "\t", "(", ",", ":", "\\", "@"]);
    all.extend(owned(&["é", "中", "\u{308}", "\u{200b}", "\u{1f600}", &"x".repeat(30), &"é".repeat(16)]));
    all
}

fn domain() -> Vec<String> {
    let mut all = owned(&["a", "Z", "d-e", "com", ".", ".", ".", "co.uk", "b", "9", "-", "--", "_", " ", "@", "!", "xn--", "\t"]);
    all.extend(owned(&["mailinator.com", "MAILINATOR.com", &"x".repeat(31), "example.", "[", "1.2.3.4"]));
    all
}

fn wide() -> Vec<String> {
    let mut all = owned(&["é", "中", "com", "a", ".", ".", ".", "ü"]);
    all.extend(domain());
    all.extend(owned(&["ß", "\u{308}", "İ", "。", "．", "\u{200d}", "\u{ad}", "\u{1f600}", "ا", &"é".repeat(40), "Ａ", "①"]));
    all.extend(owned(&["xn--mnchen-3ya", "\u{378}"]));
    all
}

/// Each text of this name that `says` sees in another way than the reference, with what the reference says.
fn differences(name: &str, seed: u32, make: impl Fn(&mut Chance) -> String, says: impl Fn(&str) -> bool) -> Vec<(String, bool)> {
    let vectors = match std::env::var("VECTORS") {
        // More of them than are kept here
        Ok(file) => std::fs::read_to_string(file).unwrap(),
        Err(_) => include_str!("../../vectors/accounts.txt").to_string(),
    };
    let line = vectors.lines().find(|line| line.split(' ').next() == Some(name)).unwrap();
    let parts: Vec<&str> = line.split(' ').collect();
    let count: usize = parts[1].parse().unwrap();
    let mut chance = Chance(seed);
    let mut found = Vec::new();
    let mut right = 0;
    for i in 0..count {
        let digit = (parts[2].as_bytes()[i / 4] as char).to_digit(16).unwrap();
        let expected = digit >> (3 - i % 4) & 1 == 1;
        right += expected as usize;
        let text = make(&mut chance);
        if says(&text) != expected {
            found.push((text, expected));
        }
    }
    assert!(right * 50 > count && right < count, "{name}: only {right} of {count} say yes");
    found
}

#[test]
fn slurs_are_the_references() {
    let found = differences("slurs", 1, slur, slurs::has_slur);
    assert!(found.is_empty(), "{} differ, such as {:?}", found.len(), &found[..found.len().min(20)]);
}

/// The time that this thread had on a CPU, in milliseconds. What else the machine does isn't in it.
fn cpu_ms() -> f64 {
    #[repr(C)]
    struct Time {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, time: *mut Time) -> i32;
    }
    const THREAD_CPUTIME: i32 = 3;
    let mut time = Time { seconds: 0, nanoseconds: 0 };
    assert_eq!(unsafe { clock_gettime(THREAD_CPUTIME, &mut time) }, 0);
    time.seconds as f64 * 1e3 + time.nanoseconds as f64 / 1e6
}

/// Of these texts of 32 KB, 64 times as long as a record key may be, each takes this matcher 2 to 8 ms of CPU time. One that went
/// through the text for each letter of a repeat took 3,059 ms for `traaaa...`, 1,550 ms for
/// `kikessss...` and 375 ms for `tr-a-a-a...`.
#[test]
fn no_text_makes_the_slur_filter_slow() {
    const LIMIT: f64 = 150.0;
    let mut slowest = (0.0, String::new());
    for start in ["", "tr", "kike"] {
        for piece in ["a", "tra", "tr4a", "kikes", "s", "nigg", "fagot", "-a", "fagg.", "c", "~", "traa.nn", "co-"] {
            let text = format!("{start}{}", piece.repeat(32 * 1024 / piece.len()));
            let begin = cpu_ms();
            std::hint::black_box(slurs::has_slur(&text));
            let took = cpu_ms() - begin;
            assert!(took < LIMIT, "{took:.1} ms for {start} and then {piece} again and again");
            if took > slowest.0 {
                slowest = (took, format!("{start} {piece}"));
            }
        }
    }
    println!("the slowest took {:.1} ms: {}", slowest.0, slowest.1);
}

#[test]
fn emails_are_the_references() {
    let make = |chance: &mut Chance| text(chance, &local(), 4) + "@" + &text(chance, &domain(), 6);
    let found = differences("emails", 2, make, email::is_allowed);
    assert!(found.is_empty(), "{} differ, such as {:?}", found.len(), &found[..found.len().min(20)]);
}

/// The reference converts such a domain with tables that we don't have, and refuses what they don't cover. We may take more
/// than it does, and never less.
#[test]
fn emails_beyond_ascii() {
    let make = |chance: &mut Chance| text(chance, &local(), 2) + "@" + &text(chance, &wide(), 6);
    let found = differences("wide-emails", 3, make, email::is_allowed);
    let refused: Vec<&(String, bool)> = found.iter().filter(|it| it.1 || it.0.is_ascii()).collect();
    assert!(refused.is_empty(), "{} are wrong, such as {:?}", refused.len(), &refused[..refused.len().min(20)]);
    println!("we take {} more, such as {:?}", found.len(), &found[..found.len().min(20)]);
}
