#!/usr/bin/env python3
"""Builds servers that differ from the one that build.py made in one place, to see what crash.py says about them.

    tools/rig/build.py --real store build
    tools/rig/crash/plants.py [NAME...]                  # all of them, to $RIG/../plants/NAME
    tools/rig/crash/plants.py --rattle COMPILER NAME...  # by Rattle's compiler, with checks and -O3, to $RIG/../plants/NAME-rattle. In a box only
    tools/rig/crash/plants.py --look                     # only whether each can still be planted in our source
    tools/limited -m 8 -t 1800 tools/rig/crash.py --binary .../plants/NAME    # has to fail, but for `small`. Never without the limit

`small` has no bug. Its options make the housekeeper do within seconds what takes it hours: crash.py --keeps-events 60 --binary .../plants/small
It gives consumers the events of the last 60 seconds, and forgets them after 70, as the server does with 24 and 25 hours. `short` has 10 and 11, for behind.py, and `keeps` a day, for
`ends.py lost`. `panics` is for ends.py, and so are the four that begin with `counts`.

The faults are only planted in a copy, in $RIG/../plants, and never in this checkout. What comes out of it is broken on purpose: it may lose data, fill the memory or never end. So run it with
tools/limited, on data of its own, and where nobody can reach it. The import takes the largest uploads, so a fault there does the most harm: those have to be named.
"""

import itertools
import os
import pathlib
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
PLANTS = RIG.parent / "plants"

# Where a start does again what the log says, before it's asked whether it has to.
AGAIN = "        'parts: for part in parts {\n            if let Some(whom) = self.accounts.step(&part, end, Account::new()) {\n"

# Files that belong to the import. Without names, what plants something there is left out.
IMPORTS = {"import", "large", "arrival", "status", "job", "pay"}

# Of each: the file, and what in it is replaced by what. More files may follow.
PLANTED = {
    "small": ("store/src/options.rs", {
        "segment_bytes: 64 * MB": "segment_bytes: 4 * MB", "segment_age_ms: 6 * HOUR": "segment_age_ms: 5_000",
        "event_bytes: 32 << 20": "event_bytes: 1 << 20", "base_bytes: 64 << 10": "base_bytes: 16 << 10",
        "forget_after_ms: 7 * 24 * HOUR": "forget_after_ms: 10_000", "checkpoint_bytes: 128 * MB": "checkpoint_bytes: 4 * MB",
        "checkpoint_age_ms: 6 * HOUR": "checkpoint_age_ms: 5_000", "mark_ms: 10_000": "mark_ms: 200", "open_files: 4096": "open_files: 16",
    }, "diamondback/src/settings.rs", {"backfill_ms: DAY_MS": "backfill_ms: 60_000", "tail_bytes: 192 << 20": "tail_bytes: 2 << 20"},
       "server/src/config.rs", {"self.backfill_ms.saturating_add(60 * 60 * 1000)": "self.backfill_ms / 6 * 7"}),
    # Answers a write when it is submitted, and not when it is durable.
    "early-answer": ("server/src/drive.rs", {
        "            reply.answer(&shared.later, response, due);\n            let Some(mut job) = unclean": "            let Some(mut job) = unclean",
        "        let server = shared.server.clone();\n        let done = move |result: io::Result<()>| {":
            "        let server = shared.server.clone();\n        let early = shared.clone();\n        let done = move |result: io::Result<()>| {",
        "        server.store.when_durable(ticket, Box::new(done));\n    }\n":
            "        reply.answer(&early.later, response, due);\n        server.store.when_durable(ticket, Box::new(done));\n    }\n",
    }),
    # Gives consumers events that aren't durable yet. Nobody can announce these by mistake any more, as only a sync makes a `Synced`. But whoever answers can forget to look,
    # and whoever submits can wake the consumers.
    "early-events": ("store/src/events.rs", {
        "            if note.position >= self.durable {\n                break;\n            }\n            if looked == LOOKED {": "            if looked == LOOKED {",
    }, "store/src/engine.rs", {
        "        Ok(Ticket(told.end()))\n": "        let wakes = self.wakes.lock().unwrap().clone();\n        for wake in wakes {\n            (*wake)();\n        }\n        Ok(Ticket(told.end()))\n",
    }),
    # Writes a blob's file a little after its row.
    "late-file": ("server/src/job.rs", {
        "            Sent::Whole(bytes) => server.files.keep(account, &cid, &base32_encode(&clock::random(10)), bytes),":
            "            Sent::Whole(bytes) => {\n                let (path, late) = (server.files.path(account, &cid), bytes.clone());\n                std::thread::spawn(move || {\n"
            "                    std::thread::sleep(std::time::Duration::from_millis(20));\n                    let _ = std::fs::create_dir_all(path.parent().unwrap());\n"
            "                    let _ = std::fs::write(path, late);\n                });\n                Ok(())\n            }",
    }),
    # A start reads the log and passes over deletes.
    "forgets-deletes": ("store/src/index.rs", {
        AGAIN: AGAIN.replace("for part", "for mut part").replace("            if let", "            if let Part::Commit { changes, .. } = &mut part {\n"
            "                changes.retain(|change| change.record.is_some());\n            }\n            if let"),
    }),
    # A start leaves out the last change of a commit with many.
    "half-commits": ("store/src/index.rs", {
        AGAIN: AGAIN.replace("for part", "for mut part").replace("            if let", "            if let Part::Commit { changes, .. } = &mut part\n"
            "                && changes.len() > 2\n            {\n                changes.pop();\n            }\n            if let"),
    }),
    # A start doesn't know that an account was deleted.
    "undead": ("store/src/accounts.rs", {
        "        Some(self.accounts.step(part, new))\n": "        if matches!(part, Part::Deletion { .. }) {\n            return None;\n        }\n        Some(self.accounts.step(part, new))\n",
    }),
    # A start knows it, and still gives out the events from before.
    "unhidden": ("store/src/index.rs", {
        "        if end > self.reached && self.feed.tell(start, end, &parts, Vec::new()).is_none() {\n":
            "        let told: Vec<Part> = parts.iter().filter(|part| !matches!(part, Part::Deletion { .. })).cloned().collect();\n"
            "        if end > self.reached && self.feed.tell(start, end, &told, Vec::new()).is_none() {\n",
    }),
    # The files of a deleted account stay.
    "keeps-files": ("server/src/files.rs", {"    pub fn forget(&self, account: u32) {\n": "    pub fn forget(&self, account: u32) {\n        if account > 0 {\n            return;\n        }\n"}),
    # A takedown leaves the sessions as they are.
    "keeps-sessions": ("server/src/subject.rs", {"        account.epoch = rows::next_epoch(account.epoch, turn.now);\n": ""}),
    # For orphans.py. The first ends a DID before the claim is on disk, and the second takes those of accounts for orphans too.
    "ends-early": ("server/src/orphans.rs", {"Ok(ticket) => sync(ticket),": "Ok(_) => {}"}),
    "ends-accounts": ("server/src/orphans.rs", {
        "        batch.meta.push((0, self.key.clone(), None));\n": "", "if server.store.account(&did).is_some() {": "if false {",
    }),
    # Takes a copy of the data for what a crash left (orphans.py).
    "trusts-copies": ("server/src/orphans.rs", {"!row.is_claimed && (row.by == BEFORE || row.by != server.process && !is_named())": "false && is_named()"}),
    # No bug either: consumers get the events of 10 seconds, for behind.py.
    "short": ("diamondback/src/settings.rs", {"backfill_ms: 60_000": "backfill_ms: 10_000"}),
    "keeps": ("diamondback/src/settings.rs", {"backfill_ms: 60_000": "backfill_ms: DAY_MS"}),
    # For crash.py --torn --start-kills 0.7. A start leaves a torn group where it is, behind the end,
    "torn-stays": ("store/src/pen.rs", {"        if mark.is_clean && mark.synced.position() == ended.end() {": "        if true {"}),
    # or takes one for damage,
    "torn-is-damage": ("store/src/group.rs", {
        "    if end < floor || is_group_behind(secret, position, bytes, at) {":
            "    if end < floor || is_group_behind(secret, position, bytes, at) || bytes.len() > at + 4 && u32_at(bytes, at) == MAGIC {",
    }),
    # or gives the log's new last file its name before the groups are in it.
    "renames-early": ("store/src/recovery.rs", {
        "    disk.rename(name, &names::segment(header.first))?;\n    disk.sync_folder(LOG)?;\n    Ok(file)\n": "    disk.sync_folder(LOG)?;\n    Ok(file)\n",
        "    file.write(0, &write_header(header))?;\n": "    file.write(0, &write_header(header))?;\n    disk.rename(name, &names::segment(header.first))?;\n",
    }),
    # For upgrade.py. The log's files get another number at their start, and those with the old one can still be read. So this one takes over the data of any
    # server without the change. The other way round it is an update that doesn't open the data.
    "next-format": ("store/src/segment.rs", {
        "    put_u32(&mut out, LOG);\n": "    put_u32(&mut out, LOG + (1 << 24));\n", "    if fields.u32()? != LOG || ": "    if fields.u32()? & !(1 << 24) != LOG || ",
    }),
    # As the newer one: the last record is missing in every list.
    "short-lists": ("server/src/read.rs", {
        "        for (key, record) in records {\n            read += ": "        let whole = records.len() - usize::from(is_done && !records.is_empty());\n"
            "        for (key, record) in records.into_iter().take(whole) {\n            read += ",
    }),
    # A consumer that comes back doesn't get one of the events that are older than 30 seconds, the last one of them.
    "drops-young": ("server/src/hose.rs", {
        "        for (_, message) in events {\n            self.messages.push_back(message);\n        }\n":
            "        let recent = self.server.store.first_event_since(clock::now_ms().saturating_sub(30_000));\n"
            "        let last = match recent {\n            Some(recent) => events.iter().rposition(|event| event.0 < recent).filter(|last| last + 1 < events.len()),\n"
            "            None => events.len().checked_sub(1),\n        };\n"
            "        for (number, (_, message)) in events.into_iter().enumerate() {\n            if Some(number) != last {\n                self.messages.push_back(message);\n            }\n        }\n",
    }),
    # For upgrade.py: takes no access token of an account whose sessions had ever ended,
    "strict": ("server/src/auth.rs", {
        "    if !found.account.still_has(epoch) {": "    if !found.account.still_has(epoch) || epoch > 0 {",
    }),
    # or doesn't let them refresh either.
    "signs-out": ("server/src/session.rs", {
        "    if expires <= turn.now || !found.account.still_has(session.epoch) {": "    if expires <= turn.now || !found.account.still_has(session.epoch) || session.epoch > 0 {",
    }),
    # No fault, and only for Rattle's compiler (--rattle): gives back what its heap keeps, every 30 seconds, and says what the process had before and after.
    "gives-back": ("diamondback/src/main.rs", {
        "    let server = Arc::new(Server::new(config, store, Lexicons::builtin()));\n":
            "    let server = Arc::new(Server::new(config, store, Lexicons::builtin()));\n    std::thread::spawn(|| {\n        let has = || {\n"
            "            let status = std::fs::read_to_string(\"/proc/self/status\").unwrap_or_default();\n"
            "            status.lines().find(|line| line.starts_with(\"RssAnon\")).unwrap_or(\"\").to_string()\n        };\n        loop {\n"
            "            std::thread::sleep(std::time::Duration::from_secs(30));\n            let before = has();\n            std::alloc::release_kept();\n"
            "            say!(\"heap: before {}, after {}\", before, has());\n        }\n    });\n",
    }),
    # Says nothing when the end of the log has overtaken a consumer.
    "quiet-gaps": ("server/src/hose.rs", {"        if gap == Gap::Forgotten {": "        if false {"}),
    # For ends.py quota. Uploads at the same time don't see each other,
    "counts-apart": ("server/src/staged.rs", {
        "    batch.expect.push((account, rows::STAGED.to_vec(), view.version()));\n    batch.meta.push(": "    batch.meta.push(",
    }),
    # or each start begins to count anew,
    "counts-anew": ("server/src/rows.rs", {
        '.number("all", self.all)': '.number(&format!("all{}", std::process::id()), self.all)',
        'waiting, all: number(&map, "all")': 'waiting, all: number(&map, &format!("all{}", std::process::id()))',
    }, "server/src/staged.rs", {"            _ => return Ok(staged),\n": "            _ => return Ok(Staged { all: 0, ..staged }),\n"}),
    # or what records name isn't counted any more,
    "counts-waiting": ("server/src/staged.rs", {"staged.all.saturating_add(size)": "staged.waiting.iter().map(|one| one.bytes).sum::<u64>().saturating_add(size)"}),
    # or what goes with its record still is.
    "counts-gone": ("server/src/write.rs", {"freed = freed.saturating_add(blob.size);": ""}),
    # Uploads that wait for a record and whose password has ended: they stay for hours if a kill comes before they are gone, or
    "keeps-ended": ("server/src/drive.rs", {"    staged::clear_all(server, &sync);\n": ""}),
    # only their rows go when a start removes them, and not their files. Or
    "keeps-their-files": ("server/src/staged.rs", {
        "        for cid in &files {\n            server.files.remove(server, account, cid);\n        }\n": "        let _ = &files;\n",
    }),
    # an app password that is revoked takes along what other ones have sent. Or
    "ends-others": ("server/src/staged.rs", {"        Some(key) => Ok(match view.meta(key.as_bytes())? {\n": "        Some(_) if true => Ok(true),\n        Some(key) => Ok(match view.meta(key.as_bytes())? {\n"}),
    # what an app has sent goes on belonging to it when the owner sends the same.
    "keeps-by": ("server/src/staged.rs", {"        _ => Some(password(turn, found)),": "        Some(Blob { by, .. }) => by.clone(),\n        _ => Some(password(turn, found)),"}),
    # The same for apps that were let in by OAuth: what they have sent stays when they are out,
    "keeps-guests-files": ("server/src/staged.rs", {
        "        Some(key) => Ok(match view.meta(key.as_bytes())? {\n            None => true,\n": "        Some(key) => Ok(match view.meta(key.as_bytes())? {\n            None if key.as_bytes().starts_with(rows::GRANTS) => false,\n            None => true,\n",
    }),
    # or a refresh token that was replaced is good again, or the end of a grant is answered and not written,
    "refreshes-again": ("server/src/oauth/exchange.rs", {"    if token.count != grant.count {\n": "    if token.count > grant.count {\n"}),
    "forgets-the-end": ("server/src/oauth/grants.rs", {
        "        Done { ended: Some(self.account), ..Done::write(response, self.write(None)) }\n": "        Done { ended: Some(self.account), ..Done::read(response) }\n",
    }),
    # or a grant outlives a new password.
    "outlives-a-password": ("server/src/oauth/grants.rs", {"    account.still_has(grant.epoch) && !is_over(grant, now)\n": "    let _ = account;\n    !is_over(grant, now)\n"}),
    # A blob that is taken down can be uploaded again once it has gone.
    "forgets-takedowns": ("server/src/rows.rs", {"        if self.takedown.is_some() { Some(Blob { is_temporary: false,": "        if false { Some(Blob { is_temporary: false,"}),
    # For races.sh, which says what these are for. No fault: each batch waits for up to 25 ms before the store looks at it,
    "pauses": ("store/src/engine.rs", {
        "    fn submit_unless(&self, batch: Batch, files: Option<Files>, is_over: impl FnOnce(&mut Index<D::File>) -> bool) -> Result<Option<Ticket>, SubmitError> {\n        if self.log.is_closed() {":
            "    fn submit_unless(&self, batch: Batch, files: Option<Files>, is_over: impl FnOnce(&mut Index<D::File>) -> bool) -> Result<Option<Ticket>, SubmitError> {\n        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();\n"
            "        std::thread::sleep(std::time::Duration::from_micros(now.as_nanos() as u64 / 100 % 25_000));\n        if self.log.is_closed() {",
    }),
    # and here the store then writes it whatever has changed since: it doesn't look at the rows that the batch expects.
    "pauses-unchecked": ("store/src/index.rs", {"        'expected: for (owner, key, version) in &batch.expect {\n": "        'expected: for (owner, key, version) in batch.expect.iter().take(0) {\n"}),
    # These are for the files of blobs, on top of "pauses": each removal of one waits before it looks at the rows, and again before the file goes,
    "pauses-files": ("server/src/files.rs", {
        "        let path = self.path(account, cid);\n        self.busy.while_unused(&path, false, || {\n": "        let path = self.path(account, cid);\n        pause();\n        self.busy.while_unused(&path, false, || {\n",
        "            if !is_needed() {\n": "            if !is_needed() {\n                pause();\n",
        "fn remove_file(path: &Path) {\n": "fn pause() {\n    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();\n"
            "    std::thread::sleep(std::time::Duration::from_micros(now.as_nanos() as u64 / 100 % 25_000));\n}\n\nfn remove_file(path: &Path) {\n",
    }),
    # and here nobody minds that it is being uploaded just then.
    "pauses-files-unpinned": ("server/src/files.rs", {
        "        if is_new || state.uploads.contains_key(path) {": "        if is_new {",
        "        let mut state = self.busy.state.lock().unwrap();\n        while state.removals.contains(path) {":
            "        let mut state = self.busy.state.lock().unwrap();\n        while false && state.removals.contains(path) {",
    }),
    # For ends.py: one request of anybody's panics on an event loop, in one of four ways, and another in the lane for passwords.
    "panics": ("server/src/drive.rs", {
        "        let step = self.job.run(&self.shared.server, place.reads());": """        for pair in self.job.asked().head.query.iter() {
            if pair.0 == "panic" {
                let length = pair.1.len();
                if length == "index".len() {
                    eprintln!("no panic, but {}", [1u8, 2][length]);
                } else if length == "overflow".len() {
                    eprintln!("no panic, but {}", u64::MAX - 7 + length as u64);
                } else if length == "unwrap".len() {
                    let nothing: Option<u64> = if place == Place::Loop { None } else { Some(1) };
                    eprintln!("no panic, but {}", nothing.unwrap());
                } else {
                    panic!("as planted, on an event loop");
                }
            }
        }
        let step = self.job.run(&self.shared.server, place.reads());""",
        "fn hash(question: &Hashing) -> Hashed {\n": "fn hash(question: &Hashing) -> Hashed {\n    if let Hashing::Check { password, .. } = question {\n        assert!(password != \"panic\", \"as planted, in a lane\");\n    }\n",
    }),
}  # fmt: skip
# These come on top of others.
ON_TOP = {"short": ["small"], "keeps": ["small"], "drops-young": ["small"], "quiet-gaps": ["small", "short"], "pauses-unchecked": ["pauses"],
          "pauses-files": ["pauses"], "pauses-files-unpinned": ["pauses", "pauses-files"]}


def by_rattle(compiler, names):
    """The same change in the .rt file. compile.py takes the checkout that it lies in, so it gets a copy."""
    root = pathlib.Path(__file__).resolve().parents[3]
    copy, out = PLANTS / "rattle/source", PLANTS / "rattle/out"
    (copy / "tools").mkdir(parents=True, exist_ok=True)
    for name in names:
        for part in ("crates/", "tools/rattle/", "tools/clauses/", "tools/strip.py", "tools/paths.py"):
            subprocess.run(["rsync", "-a", "--checksum", "--delete", f"{root / part}{'/' if part[-1] == '/' else ''}", copy / part], check=True)
        for file, changes in [pair for part in [*ON_TOP.get(name, []), name] for pair in itertools.batched(PLANTED[part], 2)]:
            plant(name, (copy / "crates" / file).with_suffix(".rt"), changes)
        command = [sys.executable, "-B", copy / "tools/rattle/compile.py", compiler, "--checked", "--link", "--optimize", "3", "--jobs", "4", "--out", out, "all"]
        made = subprocess.run(command, capture_output=True, text=True)
        if made.returncode:
            sys.exit(made.stdout[-3000:] + made.stderr[-3000:])
        shutil.copy2(out / "checked/diamondback.link", PLANTS / f"{name}-rattle")
        print(f"built {PLANTS / name}-rattle", flush=True)


def plant(name, path, changes):
    text = path.read_text()
    for old, new in changes.items():
        if text.count(old) != 1:
            sys.exit(f"{name}: {path.name} has changed, and this isn't in it once: {old}")
        text = text.replace(old, new)
    path.write_text(text)


def look():
    """Whether each text that a plant replaces is in our source once, without building anything."""
    crates, wrong = pathlib.Path(__file__).resolve().parents[3] / "crates", []
    for name in PLANTED:
        texts = {}
        for file, changes in [pair for part in [*ON_TOP.get(name, []), name] for pair in itertools.batched(PLANTED[part], 2)]:
            text = texts.get(file) or (crates / file).with_suffix(".rt").read_text()
            for old, new in changes.items():
                if text.count(old) != 1:
                    wrong.append(f"{name}: {file} has this {text.count(old)} times: {old}")
                text = text.replace(old, new)
            texts[file] = text
    sys.exit("\n".join(wrong) or 0)


def is_in_import(name):
    return any(pathlib.Path(file).stem in IMPORTS and file.startswith("server/") for file in PLANTED[name][::2])


def chosen(names):
    if warned := [name for name in names if is_in_import(name)]:
        print(f"warning: {', '.join(warned)}: a fault in the import's code. Run it with tools/limited only, and on no data that you want to keep", file=sys.stderr)
    return names or [name for name in PLANTED if not is_in_import(name)]


def main():
    if sys.argv[1:] == ["--look"]:
        return look()
    if sys.argv[1:2] == ["--rattle"]:
        return by_rattle(sys.argv[2], chosen(sys.argv[3:]))
    environment = paths.toolchain() | {
        "RUSTUP_TOOLCHAIN": "nightly-2026-08-15",
        "RUSTFLAGS": "-Awarnings --cfg real_store",
        "CARGO_BUILD_JOBS": "4",
        "TMPDIR": str(RIG.parent / "tmp"),
    }
    work = PLANTS / "build"
    work.mkdir(parents=True, exist_ok=True)
    for name in chosen(sys.argv[1:]):
        # rsync leaves alone what is the same, so cargo builds only what differs.
        for part in ("crates/", "tests/", "tools/", "Cargo.toml", "Cargo.lock"):
            subprocess.run(["rsync", "-a", "--checksum", "--delete", RIG / part if part[-1] != "/" else f"{RIG / part}/", work / part], check=True)
        for file, changes in [pair for part in [*ON_TOP.get(name, []), name] for pair in itertools.batched(PLANTED[part], 2)]:
            plant(name, work / "crates" / file, changes)
        subprocess.run([*paths.GENTLY, "cargo", "build", "-q", "-p", "diamondback"], cwd=work, env=environment, check=True)
        shutil.copy2(work / "target/debug/diamondback", PLANTS / name)
        print(f"built {PLANTS / name}", flush=True)


if __name__ == "__main__":
    main()
