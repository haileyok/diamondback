#!/usr/bin/env python3
"""tools/net/planted.py FOLDER [NUMBER..]: plants a mistake at a time in how crates/http makes room for new clients and reads behind a request (places.rt, connection.rt and event_loop.rt), or says that a body broke off (body.rt), and says which tests notice it.
FOLDER gets a copy of the tree, and the programs. Some 60 s for each. crates/http has no contracts, so nothing but these tests can."""
import pathlib, shutil, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

ROOT = paths.ROOT
TESTS = [
    "unfinished_requests_make_room", "who_makes_room_first", "who_keeps_a_place", "idle_clients_make_room", "loops_share_places", "loops_share_clients", "loops_share_memory", "a_loop_that_sleeps_gives_memory_back", "a_client_has_less_while_memory_is_short", "nobody_waits_for_a_busy_loop", "a_late_handler_blames_nobody", "connections_of_one_client",
    "who_reads_nothing_goes_first", "who_was_not_read_has_time", "answers_are_the_last_while_places_are_short", "small_requests_make_room", "who_reads_earlier_answers_keeps_its_place",
    "slow_clients_get_all_before_a_reset", "a_reset_waits_for_nobody_for_long", "who_sends_on_gets_the_answer", "who_only_pauses_is_not_read",
    "what_is_read_ahead_counts", "bodies_that_turn_out_to_be_long", "a_body_that_nobody_reads_yet",
]  # fmt: skip
PLACES, CONNECTION, LOOP, SERVING, SYS, BODY = "places.rt", "connection.rt", "event_loop.rt", "serving.rt", "sys.rt", "body.rt"
# Not here: a loop that is asked who may go has to say so before it sleeps (`asked` in `turn_until_stopped`). Without that the others go on without it 0.1 s later, and no test sees that.
# Nor `incoming.is_none()` in `may_be_stuck`: what is read of a body that is passed on would wait in the inbox, under the same limit, until its queue has room.
# Nor `queue.call = None` where a body is dropped: it only lets go of what the call holds.
PLANTS = [
    ("whoever is slowest goes, however many places the others have", PLACES, "u64::MAX - places as u64, it.order", "0, it.order"),
    ("whoever has the fewest places goes first", PLACES, "u64::MAX - places as u64, it.order", "places as u64, it.order"),
    ("a client's place counts as if its others were still there", PLACES, "            places = places.saturating_sub(1);\n", ""),
    ("a client's fastest goes first", PLACES, "u64::MAX - places as u64, it.order", "u64::MAX - places as u64, u64::MAX - it.order"),
    ("answers go before requests", PLACES, "Kind::Request | Kind::Answer => (it.kind as u8,", "Kind::Request | Kind::Answer => (7 - it.kind as u8,"),
    ("requests go before idle connections", PLACES, "Kind::Idle | Kind::Lingering | Kind::Rest => (it.kind as u8,", "Kind::Idle | Kind::Lingering | Kind::Rest => (5 + it.kind as u8,"),
    ("the newest idle connection goes first", PLACES, "(it.kind as u8, it.order, 0)", "(it.kind as u8, u64::MAX - it.order, 0)"),
    ("a client's places in the other loops don't count", PLACES, "in_loop.iter().sum()", "in_loop[of_one[0].at]"),
    ("half a head has no weight", PLACES, "let mut places = of_one.len();", "let mut places = 0;"),
    ("those that are leaving aren't counted", PLACES, ".saturating_sub(said.leaving)", ""),
    ("all go at once", PLACES, ".take(count)", ""),
    ("a round ends with the first loop's word", PLACES, "round.open = self.loops.len();", "round.open = 1;"),
    ("a loop that asks doesn't ask the others", PLACES, "            if index != at {\n", "            if false {\n"),
    ("a loop that says nothing holds up all rounds", PLACES, "            if round.open > 0 {\n                round.open = 0;", "            if round.open > 0 {\n                return None;\n            }\n            if false {\n                round.open = 0;"),
    ("there is one place too many", PLACES, "Ordering::Relaxed) < self.most", "Ordering::Relaxed) <= self.most"),
    ("a loop keeps whom it accepts", PLACES, "if !is_busy && count(index) < least {", "if false {"),
    ("a client goes to the loop with the most", PLACES, "if !is_busy && count(index) < least {", "if !is_busy && count(index) > least {"),
    ("whoever has left still counts", PLACES, "        self.shown[at].share.fetch_sub(1, Ordering::Relaxed);\n        self.leave();", "        self.leave();"),
    ("a busy loop gets clients too", PLACES, "if !is_busy && count(index) < least {", "if count(index) < least {"),
    ("nobody counts whom a loop gets", PLACES, "        self.shown[to].share.fetch_add(1, Ordering::Relaxed);\n        to", "        to"),
    ("a loop may have all memory, whatever the others hold", PLACES, "memory.saturating_sub(others).max(self.part(memory))", "memory.max(others)"),
    ("a loop has its part and no more", PLACES, "memory.saturating_sub(others).max(self.part(memory))", "memory.saturating_sub(others).min(0).max(self.part(memory))"),
    ("a loop has nothing for sure", PLACES, "memory.saturating_sub(others).max(self.part(memory))", "memory.saturating_sub(others)"),
    ("a loop that sleeps keeps what others want", LOOP, " || self.held > self.places.part(self.options.memory) {", " {"),
    ("no loop says how much it holds", LOOP, "        self.places.hold(self.index, self.held);\n        if self.held <= self.places.part", "        if self.held <= self.places.part"),
    ("a client may always have as much", LOOP, "held > most(self.places.part(self.options.memory)) && held > most(self.room())", "held > self.options.client_memory"),
    ("a client may have what he could if all were taken", LOOP, "held > most(self.places.part(self.options.memory)) && held > most(self.room())", "held > most(self.places.part(self.options.memory))"),
    ("the first second isn't free", CONNECTION, "self.paid_until = now + FIRST;", "self.paid_until = now;"),
    ("much can be paid ahead", CONNECTION, ".min(now + AHEAD)", ""),
    ("what wasn't paid stays a debt", CONNECTION, "(self.paid_until.max(since) + bytes", "(self.paid_until + bytes"),
    ("a byte pays for a second", CONNECTION, "bytes * 1000 / least.max(1))", "1000)"),
    ("what only our kernel has pays", CONNECTION, "sys::tcp_info(self.descriptor()).map_or(self.sent, |it| it.acknowledged)", "self.sent"),
    ("what a client takes of earlier answers doesn't count", CONNECTION, "        self.before = self.sent;\n", "        self.before = self.sent;\n        self.taken = self.sent;\n"),
    ("a look at an answer forgets what wasn't paid", CONNECTION, "self.pay(bytes, self.counted_at, now, least);", "self.pay(bytes, now, now, least);"),
    ("a WebSocket's silence is its client's", CONNECTION, "            self.paid_until = self.paid_until.max(now + FIRST);\n", ""),
    ("who wasn't read has no excuse", CONNECTION, "                self.excused_until = now + (now - self.unread_since).min(LONGEST_RETRY);\n", ""),
    ("who wasn't read has it for ever", CONNECTION, ".min(LONGEST_RETRY)", " * 1000"),
    ("what we read has an excuse, too", CONNECTION, "} else if self.is_overfull && self.unread_since == 0 {", "} else if self.unread_since == 0 {"),
    ("a pause of ours costs the place", CONNECTION, "        self.paid_until += waited;\n", ""),
    ("a pause of ours costs the time", CONNECTION, "        self.began += waited;\n", ""),
    ("the handler's pause is the client's", LOOP, "        if goes_on {\n", "        if false && goes_on {\n"),
    ("one that gets on goes", LOOP, "if !connection.is_behind(now, least) {", "if !connection.is_behind(now, least) && !connection.is_blocked && !connection.is_receiving() {"),
    ("nothing that comes pays", LOOP, "            connection.pay(size as u64, self.now, self.now, self.options.least_per_second);\n", ""),
    ("one goes whose handler is at work", CONNECTION, "Stage::Handling => if !self.is_receiving() {", "Stage::Handling => if self.stage == Stage::Body && !self.is_receiving() {"),
    ("an answer goes that waits for its source", CONNECTION, "Stage::Answering | Stage::WebSocket => self.is_blocked,", "Stage::Answering | Stage::WebSocket => true,"),
    ("a WebSocket goes", LOOP, "Stage::Answering => Kind::Answer,", "Stage::Answering | Stage::WebSocket => Kind::Answer,"),
    ("answers never go", LOOP, "        Stage::Answering => Kind::Answer,\n", ""),
    ("streamed bodies never go", CONNECTION, "Stage::Handling => if !self.is_receiving() {", "Stage::Handling => if self.stage == Stage::Handling || !self.is_receiving() {"),
    ("half a head never goes", CONNECTION, "Stage::Head => if self.inbox.is_empty() {", "Stage::Head => if true {"),
    ("those that wait for their client's close stay", LOOP, "Standing::May(Kind::Lingering, since) } else", "Standing::Stays } else"),
    ("an idle client gets an answer that it never asked for", LOOP, "            // Nobody has asked for anything here.\n            Stage::Head if connection.inbox.is_empty() => false,\n", ""),
    ("a second answer", LOOP, "            Stage::Body if connection.head.is_none() => self.linger(connection),\n            Stage::Lingering => false,", "            Stage::Lingering => false,"),
    ("nothing is done without descriptors", LOOP, "                            self.least = self.places.some();\n", ""),
    ("an idle client that wasn't read has no excuse", LOOP, "since + IDLE <= now && connection.excused_until <= now", "since + IDLE <= now"),
    ("the rest of a refused body goes with those that are wanted", LOOP, "        Stage::Body if connection.head.is_none() => Kind::Rest,\n", ""),
    ("memory doesn't ask who gets on", LOOP, "(connection.is_behind(self.now, self.options.least_per_second), cost)", "(false, cost)"),
    ("nobody looks while all places are taken", LOOP, "                LOOKS as u32\n", "                u32::MAX\n"),
    ("a refused client's place is lost", LOOP, "            self.assign(&mut connection, None);\n            return self.free_place();", "            return;"),
    ("a closed connection's place is lost", LOOP, "            self.free_place();\n            // If it", "            // If it"),
    ("connections are kept from answer to answer while places are short", SERVING, " || self.places.lacks() > 0", ""),
    ("a reset waits for 0.3 s, however fast its client reads", LOOP, "connection.ends_by_closing && !connection.is_behind(now, least)", "false"),
    ("a reset waits for whoever takes nothing", LOOP, "connection.ends_by_closing && !connection.is_behind(now, least)", "connection.ends_by_closing"),
    ("what a client has taken of earlier answers makes this one look fast", CONNECTION, "self.taken.saturating_sub(self.before)", "self.taken"),
    ("nobody looks at an answer whose client sends on", LOOP, "connection.deadline.min(self.now + LOOK_AGAIN)", "connection.deadline"),
    ("the first such look is the end", LOOP, "if connection.may_be_stuck() && self.limit(connection) > self.now {", "if false {"),
    ("a client that only pauses is read", LOOP, "info.window == 0 && info.silence >= LOOK_AGAIN as u32", "info.window == 0"),
    ("a client that reads nothing counts as silent", SYS, "if number(24) == 0 { 0 } else { number(56) }", "number(56)"),
    ("there is no limit for what is read ahead", CONNECTION, "self.inbox.held() <= READ_AHEAD", "true"),
    ("what is read ahead is lost", CONNECTION, "        if !self.keeps_alive {\n            // Nobody needs", "        if true {\n            // Nobody needs"),
    ("what comes behind the last answer is kept", CONNECTION, "        if !self.keeps_alive {\n            // Nobody needs", "        if false {\n            // Nobody needs"),
    ("the end counts before the requests that came ahead of it", LOOP, "size == 0 && !connection.inbox.is_empty() && connection.may_be_stuck()", "false"),
    ("whoever is silent is read, though Linux has room", LOOP, "info.window == 0 && info.silence >= LOOK_AGAIN as u32", "info.silence >= LOOK_AGAIN as u32"),
    ("memory is looked at only after all that have read ahead in a second", LOOP, "            // Thousands may read ahead in the same second.\n            self.make_room();\n", ""),
    ("of a body that turns out to be long the piece is lost with which it does", CONNECTION, "                                    gathered.extend_from_slice(piece);\n", ""),
    ("what was gathered of it is lost", SERVING, "            pipe.begin(bytes);\n", ""),
    ("its connection never reads on", BODY, "        queue.pieces.push_back(bytes);\n        queue.writer_waits = true;\n", "        queue.pieces.push_back(bytes);\n"),
    ("one that is short is read as it comes too", SERVING, "if matches!(framing, Framing::Length(length) if length > max as u64) { Admit::Stream }", "if max > 0 { Admit::Stream }"),
    ("one that says that it is long is gathered up to there", SERVING, "Admit::Either { max } => if matches!(framing, Framing::Length(length) if length > max as u64) { Admit::Stream } else { Admit::Body { max } },", "Admit::Either { max } => Admit::Body { max },"),
    ("nobody hears that a body broke off which isn't read yet", BODY, "            queue.call.take()\n", "            None::<Box<dyn FnOnce() + Send>>\n"),
    ("whoever asks after that isn't told", BODY, "            if queue.failure.is_none() {\n                queue.call =", "            if true {\n                queue.call ="),
]


def run(*command, seconds=300, **more):
    return subprocess.run([ROOT / "tools/limited", "-m", "12", "-t", str(seconds), *paths.GENTLY, *map(str, command)], capture_output=True, text=True, **more)


def failed(tree, out):
    """The tests that fail on this tree."""
    flags = ["-Coverflow-checks=on", "-Awarnings"]
    build = run(tree / "tools/net/build.sh", out, "--test", *flags)
    for name, path in (("server", "tests/server.rs"), ("starved", "attack/starved.rs")):
        if build.returncode == 0:
            build = run("rustc", "--edition", "2024", "-O", *flags, "--test", "-L", out, "--extern", "http", "--extern", "http_wire", "--crate-name", name, "-o", out / name, tree / "tools/net" / path)
    if build.returncode:
        sys.exit("it doesn't compile: " + build.stderr[:3000])
    names = []
    for command in ([out / "http_unit"], [out / "server", "--exact", *TESTS], [out / "starved", "--exact", "idle_clients_give_descriptors_back"]):
        it = run(*command, seconds=120)
        found = [line.split()[1] for line in it.stdout.splitlines() if line.startswith("test ") and line.endswith("FAILED")]
        names += found or ([f"{command[0].name} ended with {it.returncode}"] if it.returncode else [])
    return names


def main():
    folder, chosen = pathlib.Path(sys.argv[1]).resolve(), [int(it) for it in sys.argv[2:]] or range(len(PLANTS))
    tree, out = folder / "tree", folder / "out"
    shutil.rmtree(tree, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    for name in ("crates", "tools"):
        shutil.copytree(ROOT / name, tree / name, ignore=shutil.ignore_patterns("__pycache__", "target"))
    code = {name: (tree / "crates/http/src" / name).read_text() for name in (PLACES, CONNECTION, LOOP, SERVING, SYS, BODY)}
    for number in chosen:
        _, name, old, _ = PLANTS[number]
        assert code[name].count(old) == 1, f"{number} is there {code[name].count(old)} times"
    if names := failed(tree, out):
        sys.exit(f"the crate as it is: {' '.join(names)}")
    missed = 0
    for number in chosen:
        what, name, old, new = PLANTS[number]
        path = tree / "crates/http/src" / name
        path.write_text(code[name].replace(old, new))
        names = failed(tree, out)
        path.write_text(code[name])
        missed += not names
        print(f"{number:2} {what}: {'noticed by ' + ' '.join(names) if names else 'NOT NOTICED'}", flush=True)
    print(f"{len(chosen) - missed} of {len(chosen)} noticed")
    return 1 if missed else 0


if __name__ == "__main__":
    sys.exit(main())
