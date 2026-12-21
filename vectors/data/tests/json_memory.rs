//! How much memory `parse` takes for a body of a megabyte that is made to need much. It counts bytes, so the machine's load changes nothing.
use cbor::Limits;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(layout.size(), Relaxed) + layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
    // For a while there may be both.
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(size, Relaxed) + size, Relaxed);
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// As many members as fit into a megabyte
fn body(mut key: impl FnMut(u64) -> String) -> String {
    let mut text = String::from("{");
    for i in 0.. {
        let member = format!("\"{}\":0", key(i));
        if text.len() + member.len() + 2 > 1 << 20 {
            break;
        }
        if i > 0 {
            text.push(',');
        }
        text.push_str(&member);
    }
    text.push('}');
    text
}

/// Keys that are array indices are sorted apart from the others. These take 11 to 15 MB. With vectors that grow while they are filled it was up to 25 MB. One key
/// 130,000 times takes 26 MB.
#[test]
fn a_megabyte_of_members() {
    let far = |i: u64| (i * 2_654_435_761) % 4_000_000_007;
    let bodies = [
        ("no index", 20, body(|i| format!("k{}", far(i)))),
        ("every other key an index", 20, body(|i| if i % 2 == 0 { far(i).to_string() } else { format!("k{i}") })),
        ("the same, and one twice", 20, body(|i| if i == 7 { "k1".into() } else if i % 2 == 0 { far(i).to_string() } else { format!("k{i}") })),
        ("only indices", 20, body(|i| far(i).to_string())),
        ("short indices", 20, body(|i| (i * 7919 % 100_003).to_string())),
        ("one key", 40, body(|_| "a".into())),
    ];
    for (name, most, body) in &bodies {
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let json = json::parse(body.as_bytes(), &Limits { depth: 64, items: 1 << 20 });
        let peak = PEAK.load(Relaxed) - before;
        assert!(json.is_ok());
        println!("{name}: {:.1} MB for {:.1} MB", peak as f64 / 1e6, body.len() as f64 / 1e6);
        assert!(peak < most << 20, "{name}: {peak} bytes");
    }
}
