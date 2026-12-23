"""Limits that are built into the store, and much smaller ones for `STORE_LIMITS=small tools/build.py`. A test that sets the store's options small still has less in each file, list and look than these let through at once. So what
comes behind the first piece of something would only be tried by a store of the usual size."""

SMALL = {
    "spill": {
        "const RUN: usize = 8 << 20;": "const RUN: usize = 2 << 10;",
        "const RUNS: usize = 1024;": "const RUNS: usize = 3;",
        "const WALK: usize = 16 << 20;": "const WALK: usize = 8 << 10;",
        "const BUFFER: usize = 64 << 10;": "const BUFFER: usize = 512;",
        "const SUMMED: usize = 4 << 10;": "const SUMMED: usize = 128;",
    },
    "files": {"const SHEAF: usize = 256;": "const SHEAF: usize = 2;", "const PART: u64 = 16 << 20;": "const PART: u64 = 8 << 10;"},
    "export": {
        "const RECORDS: usize = 128;": "const RECORDS: usize = 5;",
        "const SCATTERED: usize = 16 << 10;": "const SCATTERED: usize = 40;",
        "const SCATTERED_BYTES: usize = 4 << 20;": "const SCATTERED_BYTES: usize = 8 << 10;",
        "const LESS: usize = 2 << 10;": "const LESS: usize = 12;",
    },
    "gathered": {"const MOST: usize = 4 << 20;": "const MOST: usize = 4 << 10;", "const SPAN: u64 = 128 << 10;": "const SPAN: u64 = 12 << 10;"},
    "many": {"const SPAN: u64 = 128 << 10;": "const SPAN: u64 = 10 << 10;"},
    "nodes": {"const MOST: usize = 64;": "const MOST: usize = 6;"},
    "view": {"const CHUNK: usize = 64;": "const CHUNK: usize = 3;"},
    "events": {"const NOTES: usize = 512;": "const NOTES: usize = 5;", "const LOOKED: usize = 2048;": "const LOOKED: usize = 11;"},
    "losses": {"const PIECE: usize = 1 << 20;": "const PIECE: usize = 8 << 10;"},
    "checkpoints": {"const BUFFER: usize = 256 << 10;": "const BUFFER: usize = 1 << 10;", "const PART: u64 = 8 << 20;": "const PART: u64 = 4 << 10;"},
    "ship": {"const AT_ONCE: usize = 1 << 20;": "const AT_ONCE: usize = 4 << 10;"},
}


def smaller(module, text):
    for old, new in SMALL.get(module, {}).items():
        if text.count(old) != 1:
            raise SystemExit(f"{module}.rt: {old!r} is there {text.count(old)} times")
        text = text.replace(old, new)
    return text
