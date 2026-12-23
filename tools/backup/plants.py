#!/usr/bin/env python3
"""Builds servers with a fault in what decides whether a backup is good, to see whether kills.py notices.

    tools/rig/build.py --real store build
    tools/backup/plants.py [NAME...]          # all of them, to $RIG/../plants/NAME
    tools/backup/plants.py --look             # only whether each can still be planted in our source
    tools/limited -m 8 -t 900 tools/backup/kills.py --binary .../plants/NAME --rounds 25        # has to fail

Three of them show only with a bucket that takes its time, as kills hardly hit the moment in which something is on its way to a folder:

    tools/backup/bucket.py --port 9000 --slow things/:3
    kills.py --store http://127.0.0.1:9000/bucket --lost 120 --binary .../plants/files-late --pictures 0 --pause 0.05 --seconds 8 --accounts 6
    kills.py --store http://127.0.0.1:9000/bucket --lost 120 --blobs 120 --binary .../plants/forgets-blobs --pause 0.4 --seconds 12 --accounts 6

`load-early` needs repositories that come as a whole: kills.py --import, and `files-late` shows with these to a folder too.

And `early-checkpoint` with --every 200, at points just behind a checkpoint. `small` has to pass all of these, and so has `no-gate`.

The faults are planted in a copy, as those of tools/rig/crash/plants.py are, on top of its `small`.
"""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "rig/crash"))
import plants  # noqa: E402

LANE, STANDING, SENDER, RESTORE, FIRST = "backup/src/lane.rs", "backup/src/standing.rs", "backup/src/sender.rs", "backup/src/restore.rs", "backup/src/first.rs"

PLANTED = {
    # The log goes on while files that it names are on their way, and nobody notes that, so all of it is said to be safe.
    "files-late": (LANE, {"            self.files.insert(account, (start, self.senders.bring(&names)));": "            let _ = (start, self.senders.bring(&names));"},
                   "backup/src/running.rs", {"way.common.is_over() || way.common.is_away() || way.senders.are_there(paths)": "way.common.is_over() || paths.len() < usize::MAX"}),
    # Nobody sends files before the log names them. That is no fault: the piece waits.
    "no-gate": ("backup/src/running.rs", {"                way.senders.begin(paths);\n": "                let _ = paths;\n"}),
    # The last group of a piece is left out.
    "drops-group": ("store/src/ship.rs", {
        "        // What is left has to be a part": "        if piece.groups.len() > 2 {\n            let length = piece.groups.pop().unwrap() as usize;\n            piece.bytes.truncate(piece.bytes.len() - length);\n            piece.batches.retain(|batch| batch.1 <= piece.bytes.len());\n        }\n        // What is left has to be a part",
    }),
    # And the name of the piece says so. The next one begins behind it.
    "skips-group": ("store/src/ship.rs", {
        "            from += size;\n            piece.end += size as u64;\n        }\n":
            "            from += size;\n            piece.end += size as u64;\n        }\n        if piece.groups.len() > 40 {\n            let length = piece.groups.pop().unwrap() as usize;\n"
            "            piece.bytes.truncate(piece.bytes.len() - length);\n            piece.batches.retain(|batch| batch.1 <= piece.bytes.len());\n            piece.end -= length.next_multiple_of(4096) as u64;\n            from = bytes.len();\n        }\n",
    }, LANE, {"        self.at = name.end;\n": "        self.at = name.end + if logged > 40 * 4096 { 4096 } else { 0 };\n"}),
    # A checkpoint is said to need less of the log than it does.
    "short-of-log": (LANE, {"let oldest = self.common.shipping.segments().first()": "let oldest = self.common.shipping.segments().last()"}),
    # It is said to be good for points from before its end.
    "early-checkpoint": (LANE, {"        let end = self.common.shipping.durable();\n": "        let end = newest;\n"}),
    # After a start the log goes on where it is, and not where the backup ends.
    "leaves-gap": (STANDING, {"    Ok(Look::Ours { life: last, at, whole: whole.min(at), unread })": "    let at = at.max(durable);\n    Ok(Look::Ours { life: last, at, whole: whole.min(at), unread })"}),
    # A time is given to a piece that has less than what was durable then.
    "early-time": (LANE, {"        let is_all = piece.end >= piece.durable;\n        if is_all {\n            self.sure_ms": "        let is_all = true;\n        if is_all {\n            self.sure_ms"}),
    # Blobs aren't sent when the log names them,
    "no-blobs": (LANE, {"                            self.senders.send_first(Order::new(Source::Blob": "                            group.done(String::new(), Came::There(0));\n                            let _ = (Order::new(Source::Blob"}),
    # or those that were on their way when the server died are forgotten.
    "forgets-blobs": ("backup/src/common.rs", {"            is_rooted: false,\n            is_compared: false,\n": "            is_rooted: true,\n            is_compared: true,\n"}),
    # A file that can't be read here isn't in any list of what is lacking. For unread.py.
    "says-well": ("backup/src/common.rs", {"        if is_new {\n            self.lacks_changed.fetch_add(1, Ordering::AcqRel);\n        }\n    }\n\n    /// It can be read again": "        lacks.clear();\n        if is_new {\n            self.lacks_changed.fetch_add(1, Ordering::AcqRel);\n        }\n    }\n\n    /// It can be read again"}),
    # No fault: what can't be read is given up after a third of a minute, and not after a day. For kept.py, and so are these.
    "hasty": ("store/src/options.rs", {"patience_ms: 24 * HOUR": "patience_ms: 20_000"}),
    # The real limits, but a file of the log is full after 25 seconds. With writes of some megabytes in a second each becomes several larger pieces. For kills.py --longest 120000.
    "short-log": ("store/src/options.rs", {"segment_age_ms: 6 * HOUR": "segment_age_ms: 25_000"}),
    # The log goes out piece after piece as long as somebody writes, and nothing else ever has its turn: no new checkpoint gets there. Needs a bucket that takes its time, bucket.py --slow log/:1.5, and kills.py --longest 2000 --seconds 20.
    "never-rests": (LANE, {"                    if is_all {\n                        // What has come": "                    if is_all && self.at == 0 {\n                        // What has come"}),
    # Each attempt to begin with a backup has a new name, so two of its own look like two servers. Needs a bucket whose answers come too late: bucket.py --late 0.4 --late-seconds 8.
    "new-names": (STANDING, {"        Some((id, _)) => id,\n": "        Some((id, _)) => id.wrapping_add(1),\n"}),
    # A picture that somebody has deleted before it was sent holds nothing up, though the log that says so isn't there yet.
    "claims-early": (LANE, {"if group.has(Came::Gone) {": "if group.has(Came::Gone) && self.at == 0 {"}),
    # Every limit that is built into the backup is small: parts, pieces, pages, what is remembered and what waits. So each of these comes to its end again and again. No fault either: kills.py has to find nothing.
    "tiny": ("backup/src/names.rs", {"pub const PART: usize = 4 << 20;": "pub const PART: usize = 20 << 10;"},
             LANE, {"const MOST: usize = 8 << 20;": "const MOST: usize = 256 << 10;", "const MANY: usize = 16;": "const MANY: usize = 4;"},
             "backup/src/texts.rs", {"pub const ENTRIES: usize = 40_000;": "pub const ENTRIES: usize = 7;"},
             "backup/src/lister.rs", {"const PAGE: usize = 256;": "const PAGE: usize = 2;"},
             "backup/src/common.rs", {"const KNOWN: usize = 50_000;": "const KNOWN: usize = 20;"},
             SENDER, {"const WAITING: usize = 64;": "const WAITING: usize = 2;"},
             "backup/src/bucket.rs", {"max-keys=1000": "max-keys=5"},
             RESTORE, {"all.last().copied(), 4096)": "all.last().copied(), 3)"},
             "server/src/restored.rs", {"const PAGE: usize = 200;": "const PAGE: usize = 2;"},
             "server/src/orphans.rs", {"const PAGE: usize = 100;": "const PAGE: usize = 2;"},
             "server/src/spaces/restored.rs", {"const PAGE: usize = 500;": "const PAGE: usize = 2;"},
             "server/src/rows.rs", {"view.scan_meta(BLOBS, after, 1000)?": "view.scan_meta(BLOBS, after, 3)?", "if found.len() == 1000 {": "if found.len() == 3 {"},
             "store/src/ship.rs", {"const AT_ONCE: usize = 1 << 20;": "const AT_ONCE: usize = 4096;"}),
    # Where a larger piece ends inside of a small one, and the next larger one isn't there, the log is over.
    "strict-line": ("backup/src/history.rs", {"best.filter(|piece| piece.end > log.end)": "best.filter(|piece| piece.end > log.end && piece.start == log.end)"}),
    # Nor is this one: a file of the log lasts a minute, so that enough small pieces of it go into a larger one. For many.py.
    "aged": ("store/src/options.rs", {"segment_age_ms: 5_000": "segment_age_ms: 60_000"}),
    # A list doesn't say that it was made without an account that can't be read,
    "forgets-accounts": ("backup/src/lister.rs", {"let list = List { life, start, end, time_ms, broken };": "let list = List { life, start, end, time_ms, broken: broken.min(0) };"}),
    # or nobody who cleans looks at that.
    "cleans-blindly": ("backup/src/cleaning.rs", {".rposition(|(list, _)| list.broken == 0)?;": ".rposition(|(list, _)| list.broken < u32::MAX)?;"}),
    # What the store had to leave out isn't noticed.
    "sees-no-loss": ("backup/src/lister.rs", {"            Ok(true) => pass.broken.entry(account).or_default().has_lost = true,\n": "            Ok(true) => {}\n"}),
    # Others hear that an account was deleted that a restore has left off, before it comes again.
    "tells-deletion": ("server/src/deletion.rs", {"        Some(message) => Obj::new().text(\"message\", message).response(),\n": "        Some(message) => {\n            batch.events.push(status::event(turn, found.number, &found.did, Some(\"deleted\")));\n            Obj::new().text(\"message\", message).response()\n        }\n"}),
    # An old server isn't told that another one goes on with its backup,
    "two-lives": (STANDING, {"    if claimed.first > first {\n": "    if claimed.first > first {\n        let at = common.shipping.durable();\n        return Ok(Look::Ours { life: last, at, whole: at, unread: Vec::new() });\n    }\n    if claimed.first > first {\n",
                             # The other one's sign says it too.
                             "        && sign.time_ms > us.newest_ms.load(Ordering::Acquire)\n": "        && sign.time_ms == 0\n"}),
    # nor that it is still running,
    "impatient": (STANDING, {"        if sign.is_over || sign.process == self.process || age >= SILENT {": "        if sign.is_over || sign.process == self.process || age < u64::MAX {"}, FIRST, {"!sign.is_over && age < SILENT)": "false)"}),
    # and older data may go on.
    "takes-copies": (STANDING, {"    if pieces.iter().any(|piece| piece.end > durable) {\n": "    if pieces.iter().any(|piece| piece.end > durable) {\n        return Ok(Look::Ours { life: last, at: durable, whole: durable, unread: Vec::new() });\n    }\n    if pieces.iter().any(|piece| piece.end > durable) {\n"}),
    # The numbers jump over what is in the backup, and not over what the old server may have given out since.
    "short-jump": (FIRST, {"const FAR: u64 = 1 << 40;": "const FAR: u64 = 1 << 12;", "const FASTEST: u64 = 32_768;": "const FASTEST: u64 = 0;",
                             "ahead.max(first_position(now).unwrap_or(0))": "ahead.max(first_position(0).unwrap_or(0))"}),
    # An object that is shorter than any of ours ends the server. stranger.py hardly ever has one in the right place, and the crate's tests do.
    "trusts-lengths": (SENDER, {"one.length == its.saturating_add(MORE as u64)": "one.length - MORE as u64 == its"}),
    # The revs go by our own clock, though the old server's was ahead. For clocks.py.
    "own-clock": ("server/src/turn.rs", {"            tids.begin_at(restore.at_ms.saturating_mul(1000).saturating_add(given));\n": "            let _ = restore;\n"}),
    # Nobody hears that what is in spaces has gone back. For after.py.
    "spaces-forgotten": ("server/src/restored.rs", {"&& !tell_spaces(server, number, did, sync)": "&& !(tell_spaces::<S> as usize != 0)"}),
    # An account that has left since the point is said to be active, as it had just become that. For after.py too.
    "said-again": ("server/src/restored.rs", {"        if found.is_empty() {\n            break;\n        }\n        submit(Batch {": "        if found.is_empty() || number_of(&found) > 0 {\n            break;\n        }\n        submit(Batch {",
                                             "/// How many accounts one batch of `mark` is about": "fn number_of(found: &[(Vec<u8>, Vec<u8>)]) -> usize {\n    found.len()\n}\n\n/// How many accounts one batch of `mark` is about"}),
    # The signs, and the word that it is behind, go by a clock that somebody sets. For clocks.py too.
    "wall-clock": ("backup/src/common.rs", {"        (self.began.elapsed().as_millis() as u64).saturating_add(1)": "        now_ms()"}),
    # Whoever comes back with a number that is lost isn't told.
    "says-nothing": ("server/src/turn.rs", {"restore.from < position.0 && position.0 < restore.to": "restore.from < position.0 && position.0 < restore.from"}),
    # Others don't hear which records the accounts have now.
    "no-sync": ("server/src/restored.rs", {"    batch.events.push(repo::sync_event(&name, &commit, &time, now));\n": ""}),
    # They do, but with the old rev.
    "same-rev": ("server/src/restored.rs", {"let rev = server.next_rev(head.rev).ok()?;": "let rev = syntax::Tid::from_u64(head.rev.as_u64() + 1);"}),
    # A new life goes on from an older one by the positions alone, though the copy had gone on by itself. For rare.py. kills.py --copies 0.9 comes to it in some of its runs.
    "one-log": (STANDING, {"is_line_ours(common, hand, &claims, base)? == Some(true)": "is_line_ours(common, hand, &claims, base)?.is_some()"}),
    # A 404 from something in front of the bucket is taken for a word of the bucket, and a thread ends at it. For rare.py.
    "gives-up": ("backup/src/bucket.rs", {"404 if code != \"NoSuchBucket\" => Fault::Away(why),": "404 if code != \"NoSuchBucket\" => Fault::Missing,"}),
    # What a restore finds wrong isn't said: a blob that is missing.
    "silent": (RESTORE, {"            lacking.lock().unwrap().push(format!": "            let _ = (format!"}),
}  # fmt: skip

plants.PLANTED |= PLANTED
plants.ON_TOP |= {name: ["small"] for name in PLANTED}
plants.ON_TOP |= {name: ["small", "hasty"] for name in ("forgets-accounts", "cleans-blindly", "sees-no-loss", "tells-deletion")}
plants.ON_TOP |= {"short-log": [], "strict-line": ["short-log"], "never-rests": ["short-log"]}
plants.IMPORTS = set()

if __name__ == "__main__":
    if not sys.argv[1:]:
        sys.argv += PLANTED
    plants.main()
