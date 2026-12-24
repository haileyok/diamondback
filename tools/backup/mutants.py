#!/usr/bin/env python3
"""Plants faults into what decides which old objects go and where the log goes on, one at a time, and says whether the tests notice.

    tools/rig/build.py --real store build
    tools/backup/mutants.py [WORD..]        # only those that have one of these words

They are planted in a copy of what build.py has made, $RIG/../mutants, and never here. What the whole server does with a fault in the rest is for plants.py and kills.py.
"""

import os
import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
WORK = RIG.parent / "mutants"

MUTANTS = [
    ("cleaning", "partition_point(|(list, _)| list.time_ms <= since).saturating_sub(1)", "partition_point(|(list, _)| list.time_ms <= since)"),
    ("cleaning", "take_while(|(_, its_ms)| *its_ms <= time_ms)", "take_while(|(_, its_ms)| *its_ms <= time_ms + 7_200_000)"),
    # Whose clock was behind for a while, or is ahead since a moment.
    ("cleaning", "by_end.iter().zip(latest(&times, before))", "by_end.iter().zip(times)"),
    ("cleaning", "lists.iter_mut().zip(latest(&times, 0))", "lists.iter_mut().zip(times)"),
    ("cleaning", "last.saturating_sub(*before) > DAY + 2 * HOUR", "last.saturating_sub(*before) > 4000 * DAY"),
    ("history", "time_ms.max(self.came.get(name).copied().unwrap_or(0))", "time_ms"),
    ("cleaning", "behind.saturating_sub(2)", "behind"),
    ("cleaning", "filter(|(checkpoint, _)| checkpoint.end <= at)", "filter(|(checkpoint, _)| checkpoint.end <= at + 65536)"),
    ("cleaning", "Some(first) if behind > 0 => first.oldest,", "Some(first) if behind > 0 => first.from,"),
    ("cleaning", "Some(first) if behind > 0 => first.oldest,", "Some(first) => first.oldest,"),
    ("cleaning", "if piece.end > from && piece.start < until {", "if piece.start > from && piece.start < until {"),
    ("cleaning", "if piece.end > from && piece.start < until {", "if piece.end > from && piece.end <= until {"),
    ("cleaning", "history.lives.range(oldest..)", "history.lives.range(oldest.max(2)..)"),
    ("cleaning", "**life <= whole.life && is_good(**life)", "history.newest(**life).is_some()"),
    ("cleaning", "let before = begun_ms.saturating_sub(DAY);", "let before = begun_ms + DAY;"),
    ("cleaning", "Ok(false) if one.time_ms < before => drop(hand, one)?,\n                Ok(_) => {}", "Ok(false) => drop(hand, one)?,\n                Ok(true) => {}"),
    ("cleaning", "while next.is_some_and(|(its, _)| its < *name)", "if next.is_some_and(|(its, _)| its < *name)"),
    ("cleaning", "found |= next", "found = next"),
    ("cleaning", "let is_old = |one: &Found| one.time_ms < now.saturating_sub(DAY);", "let is_old = |_: &Found| true;"),
    ("plan", "if log.end != at {\n", "if log.end > at {\n"),
    ("plan", "let end = if piece.end < until { piece.end } else { until };", "let end = piece.end;"),
    ("history", "if claim.base.is_none() { Some(claim.first) } else { None }", "Some(claim.first)"),
    ("history", "if checkpoint.end <= point.at\n", "if checkpoint.from < point.at + 4096\n"),
    ("history", "if piece.end <= self.end || self.avoid", "if piece.end <= self.end + 10 || self.avoid"),
    ("history", "before == it && its.count == part.count && its.number.checked_add(1) == Some(part.number)", "before == it && its.count == part.count"),
    # What a restore says of a moment.
    ("history", "if to > at && !goes_on {", "if to > at {"),
    ("history", "if to > at && !goes_on {", "if to > at && !goes_on && false {"),
    ("history", "bases.chain(self.ends.get(&life).copied()).chain(shipped.get(&life).copied())", "bases.chain(self.ends.get(&life).copied())"),
    ("history", "bases.chain(self.ends.get(&life).copied()).chain(shipped.get(&life).copied())", "self.ends.get(&life).copied().into_iter().chain(shipped.get(&life).copied())"),
    ("history", "filter(|lost| *lost > point.life && !has_later)", "filter(|lost| *lost > point.life)"),
    ("history", "            if its.claim.time_ms > time_ms {\n                continue;\n            }\n            if its.stands_alone", "            if its.stands_alone"),
    ("restore", "wanted = wanted.max(then(source, &history, time_ms)?);", "wanted = wanted.max(None);", "a_moment_inside_of_a_spoilt_piece"),
    # Lists that were made without an account that couldn't be read.
    ("cleaning", ".rposition(|(list, _)| list.broken == 0)?", ".rposition(|(list, _)| list.broken < u32::MAX)?"),
    ("cleaning", "let since = if first < usual { whole.time_ms } else { since };", "let since = if first < usual { since } else { since };"),
    ("cleaning", "    asked.push(lists[first]);\n", ""),
    ("cleaning", "called(&lists[first..])", "called(&lists[usual..])"),
    # What a real server does with these is in tests/backup.rs, and the last word says which of them it is.
    ("lister", "let list = List { life, start, end, time_ms, broken };", "let list = List { life, start, end, time_ms, broken: broken.min(0) };", "a_top_that_only_the_backup_has"),
    ("lister", "File::open(path).and_then(|file: File| file.metadata()).is_ok_and(|its| its.len() == length)", "path.exists()", "a_blob_that_only_the_backup_has"),
    ("sender", "let looked = if is_new { Ok(()) } else { self.look_over(source, &local) };", "let looked = if is_new || common.every_ms > 0 { Ok(()) } else { self.look_over(source, &local) };", "that_only_the_backup_has"),
    ("sender", "common.lack(&it, if there.is_some() { Held::All } else { Held::Nothing }, &why, Some(source.clone()));", "common.lack(&it, Held::Nothing, &why, Some(source.clone()));", "that_only_the_backup_has"),
    ("sender", "if there.is_none() && is_gone && it.kind == Kind::Blob {", "if is_gone && it.kind == Kind::Blob {", "a_blob_that_only_the_backup_has"),
    ("refetch", "let Err(why) = look() else { return Ok(()) };", "let Err(why) = File::open(&place).map(|_| ()) else { return Ok(()) };", "a_blob_that_only_the_backup_has"),
    ("first", "(its.there, its.seen_ms) = (at, time_ms);", "(its.there, its.seen_ms) = (its.there, time_ms);", "a_folder_from_an_old_trial"),
    ("first", "    if !has_it {", "    if !has_it && made.is_empty() {", "a_folder_from_an_old_trial"),
    ("first", "let is_done = origin.to > 0 && settle(", "let is_done = origin.to == 1 && settle(", "a_first_start_that_is_cut_off"),
    ("first", "        origin.save(folder)?;\n        jump(", "        jump(", "a_first_start_that_is_cut_off"),
    ("first", "ours.max(seen.seen_ms).max(seen.theirs_ms)", "ours.max(seen.theirs_ms >> 63)", "a_clock_that_was_ahead"),
    ("sender", "if !*is_new || count > 1 || common.has_sent(name, 0) => self.parts_there(hand, name, length)?,", "if !*is_new || common.has_sent(name, 0) => if common.has_sent(name, 0) { (0..count).collect() } else { self.parts_there(hand, name, length)? },", "a_blob_that_comes_again"),
    ("sender", "self.send_first(Order { is_new: true, after, ..Order::new(Source::File(path.clone()), group, None) });", "self.send_first(Order { is_new: false, after, ..Order::new(Source::File(path.clone()), group, None) });", "a_name_that_comes_again"),
    ("standing", "if sign.is_over || sign.process == self.process", "if sign.process == self.process", "a_server_comes_back"),
    ("restore", "        if !wanted.contains(path.as_path()) {", "        if wanted.is_empty() && folder.is_file() {", "an_attempt_for_another_point"),
    ("restore", "io::ErrorKind::InvalidData => Lack::Before(before, error.to_string()),\n", "_ if point.at > 0 => Lack::Before(before, error.to_string()),\n", "a_disk_that_takes_nothing"),
    # Each of these ends a thread, and in the program everything, when a bucket has lengths and numbers that nobody would write.
    ("sender", "one.length == its.saturating_add(MORE as u64)", "one.length - MORE as u64 == its", "a_bucket_of_a_stranger"),
    # Of two that wanted to begin at once one goes on, and nothing else counts.
    ("history", "its.len() > 1 || Some(**life) == last", "its.len() > 1000 && Some(**life) == last", "two_claims_of_one_life"),
    ("standing", "if hand.first_behind(&names::pieces(last), \"\")?.is_none() {", "if last == 0 {", "two_claims_of_one_life"),
    ("standing", "kept.map_or(claim.store == store, |kept| kept == *id)", "claim.life > 0 && kept == Some(*id)", "two_claims_of_one_life"),
    # A checkpoint that needs log which is gone is of no use.
    ("lister", "common.floor.fetch_max(floor, Ordering::AcqRel);", "let _ = floor;", "a_checkpoint_from_before_a_gap"),
    ("lister", "checkpoint.oldest >= floor && checkpoint.end", "checkpoint.end", "a_checkpoint_from_before_a_gap"),
    ("lane", "self.checkpoints.retain(|(_, oldest)| *oldest >= floor);", "self.checkpoints.retain(|(_, oldest)| *oldest > 0);", "a_checkpoint_from_before_a_gap"),
    # What is safe goes on while the log is behind, and while some of it goes out again nothing behind that is safe.
    ("lane", "self.note(None);", "", "what_is_safe_while_it_is_behind"),
    ("lane", "status.safe = status.safe.min(safe);", "let _ = safe;", "what_is_safe_while"),
    # A server that is refused leaves its data as they were.
    ("running", "is_open: AtomicBool::new(false)", "is_open: AtomicBool::new(true)", "an_older_copy_that_is_refused"),
    ("running", "self.gate.is_open.store(true, Ordering::Release);", "", "a_checkpoint_from_before_a_gap"),
    # Two logs that have the same positions aren't one.
    ("standing", "is_line_ours(common, hand, &claims, base)? == Some(true)", "is_line_ours(common, hand, &claims, base)?.is_some()", "a_copy_that_went_on"),
    ("standing", "ours.first != theirs.first || ", "", "a_copy_that_went_on"),
    ("standing", "&& is_line_ours(common, hand, &claims, &base)? == Some(false)", "&& is_line_ours(common, hand, &claims, &base)?.is_none()", "a_life_on_what_another"),
    ("standing", "if is_ours(common, hand, &before)? == Some(false) {", "if is_ours(common, hand, &before)?.is_none() {", "a_life_on_what_another"),
    ("history", "(first..last).contains(*life)", "(last..last).contains(*life)", "a_life_that_was_given_up"),
    ("restore", "is_some_and(|until| point.at > *until)", "is_some_and(|until| point.at < *until)"),
    ("restore", "if wish.time_ms.is_none() { history.kept() }", "if wish.time_ms == Some(1) { history.kept() }", "a_life_that_has_only_begun"),
    ("history", " || its.stands_alone() {", " {"),
    ("history", "its.claim.base.filter(|base| base.life > 0).map(|base| (base.life, base.at))", "None"),
    ("plan", "    base == life && its_at == at && life > 0 && last.named", "    last.named", "a_life_that_goes_on_from_none"),
    ("lister", "claim.base.is_none());", "claim.life > 0);", "a_life_that_goes_on_from_none"),
    ("lister", "pass.doubted.binary_search(&name).is_ok()", "pass.doubted.len() > 1_000_000", "a_file_of_the_other_server"),
    # A thread that ends says so.
    ("common", "common.has_ended(&thread);", "let _ = &thread;", "a_thread_that_ends"),
    # A 404 that isn't the bucket's says nothing.
    ("bucket", 'Fault::Away(why),\n        408', 'Fault::Missing,\n        408'),
    ("bucket", '"Code") == Some("NoSuchKey")', '"Code") != Some("NoSuchBucket")'),
    # Where the log goes on behind a larger piece, and which moment inside of one is the last that somebody may have.
    ("plan", "if piece.end <= log.end || until", "if piece.end <= log.end || piece.start != log.end || until"),
    ("plan", "Some(best) => piece.end >= best.end", "Some(best) => piece.end <= best.end"),
    ("history", "let Some((inside, _, _)) = last else { break };", "let Some((inside, _, _)) = last.filter(|_| piece.start <= at) else { break };"),
    ("history", "if can_be(at) && best.is_none_or(|best| at > best.at) {", "if can_be(at) && best.is_none() {"),
    ("history", "from.dedup_by_key(", "from.reverse();\n        from.dedup_by_key("),
    ("history", "least.max(from.saturating_add(1))", "least"),
    ("first", "(its.there, its.seen_ms) = (at, time_ms);", "(its.there, its.seen_ms) = (at, time_ms.max(its.seen_ms));", "a_clock_that_was_ahead"),
    ("cleaning", "const DOUBLE: u64 = 2 * DAY;", "const DOUBLE: u64 = DAY;", "a_larger_piece"),
    ("growth", "(std::cmp::Reverse(*bytes), *account)", "(std::cmp::Reverse(*account), *account as u32)"),
    ("growth", "if now.saturating_sub(self.from) < DAY {", "if now < DAY {"),
    ("checking", "its_sign.map_or(0, |sign| sign.whole)", "its_sign.map_or(0, |_| 0)", "a_file_that_has_gone"),
    ("checking", "for cut in &cuts {", "for cut in cuts.iter().filter(|cut| cut.until > from) {", "a_piece_in_front"),
    ("checking", "one.length.saturating_sub(MORE as u64)", "(one.length - MORE as u64)", "a_bucket_of_a_stranger"),
    # Of a life, or of a backup, only names are left.
    ("history", 'hand.first_behind("index/", ', 'hand.first_behind("index-/", ', "a_life_of_which"),
    ("history", 'hand.first_behind("lists/", ', 'hand.first_behind("lists-/", ', "a_life_of_which"),
    ("history", "        lost.extend(between);\n", "", "a_life_of_which"),
    ("history", "filter(|claim| Some(claim.first) == start)", "filter(|claim| Some(claim.first) != start)"),
    ("history", "([one, ..], _) | ([], [one, ..]) => Some(((*one).clone(), false))", "([one, ..], _) | ([], [one, ..]) => Some(((*one).clone(), true))"),
    ("history", "if !is_sure && !(pieces.is_empty()", "if !is_sure && (pieces.is_empty()", "two_claims_and"),
    ("restore", "filter(|(_, to)| *to > at)?", "filter(|(_, to)| *to > at + (1 << 40))?", "the_other_backup"),
    ("restore", "if self.short.is_some() || self.is_followed {", "if self.short.is_some() {", "the_other_backup"),
    ("restore", "(self.is_all, self.is_newest) = (false, false);", "self.is_newest = false;", "the_other_backup"),
    # What check-backup says that is missing, and what it says that is on its way.
    ("checking", "Some(what) if *start >= settled => {", "Some(what) if *start > 0 => {", "a_blob_that_has_gone"),
    ("checking", "Some(what) if *start >= settled => {", "Some(what) if *start == 1 => {", "a_blob_that_has_gone"),
    ("checking", "                        its.blobs.remove(&(owner, key));\n", "", "a_blob_that_has_gone"),
    ("checking", "            Some(what) => gone.push(what.clone()),\n", "            Some(_) => {}\n", "a_blob_that_has_gone"),
    ("checking", "blobs, brought: &brought, faults }", "blobs: 0, brought: &brought, faults }", "a_blob_that_has_gone"),
]


def main():
    # With words behind it only those whose texts have one of them.
    chosen = [mutant for mutant in MUTANTS if not sys.argv[1:] or any(word in " ".join(mutant) for word in sys.argv[1:])]
    environment = paths.toolchain() | {"RUSTUP_TOOLCHAIN": "nightly-2026-08-15", "RUSTFLAGS": "-Awarnings --cfg real_store", "CARGO_BUILD_JOBS": "4", "TMPDIR": str(RIG.parent / "tmp")}
    WORK.mkdir(parents=True, exist_ok=True)

    def test(which):
        which = ["--test", "backup", which] if which else ["-p", "backup", "--lib", "--test", "backup_cleaning"]
        command = [*paths.GENTLY, "cargo", "test", "-q", "-p", "rig_tests", *which]
        return subprocess.run(command, cwd=WORK, env=environment, capture_output=True, text=True)

    missed = 0
    for number, (file, old, new, *which) in enumerate([("", "", ""), *chosen]):
        for part in ("crates/", "tests/", "tools/", "Cargo.toml", "Cargo.lock"):
            subprocess.run(["rsync", "-a", "--checksum", "--delete", RIG / part if part[-1] != "/" else f"{RIG / part}/", WORK / part], check=True)
        if number == 0:
            # The last fault of the run before is gone from the files, with times from before it was built, and so cargo wouldn't notice.
            for path in (WORK / "crates/backup/src").glob("*.rs"):
                path.touch()
        if file:
            path = WORK / f"crates/backup/src/{file}.rs"
            text = path.read_text()
            if text.count(old) != 1:
                sys.exit(f"{file} has changed, and this isn't in it once: {old}")
            path.write_text(text.replace(old, new))
        done = test(which[0] if which else None)
        is_built = "error[" not in done.stderr and "could not compile" not in done.stderr
        if number == 0:
            if done.returncode:
                sys.exit(f"the tests fail without a fault:\n{done.stdout[-3000:]}{done.stderr[-3000:]}")
            continue
        word = "NOT BUILT" if not is_built else "noticed" if done.returncode else "MISSED"
        missed += word != "noticed"
        print(f"{word:9} {file}: {old.strip()[:90]} -> {new.strip()[:90]}", flush=True)
    print(f"{len(chosen) - missed} of {len(chosen)} were noticed")
    sys.exit(1 if missed else 0)


main()
