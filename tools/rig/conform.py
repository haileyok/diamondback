#!/usr/bin/env python3
"""Compare the rig's build with the reference PDS, and say by scenario what passed.

    tools/rig/conform.py run NAME [--store SWITCHES] [--set DIAMONDBACK_X=y]... [arguments of conformance/run.sh diff: M1, -run 'repo/', ...]
    tools/rig/conform.py read NAME [--against OTHER]     # what an earlier run found; and what differs between two runs
    tools/rig/conform.py table NAME...                   # write conformance/RESULTS.md from these runs, in this order
    tools/rig/conform.py stop

`run` starts a fresh pair with conformance/run.sh, keeps the log and the reports in conf/runs/NAME, and then reads them. SWITCHES are those of the
model store, as `cold=0.2,conflict=0.05`. --set gives our server one more setting: the scenarios of OAuth need `--set DIAMONDBACK_OAUTH=true`,
and those of spaces, with the one named `oauth`, `--set DIAMONDBACK_SPACES=true`.

Scenarios come out in three groups: those that pass, those that fail only because a handler is still a stub (it answers 501 to everything, which is read from
crates/server's source) or because the harness has to call a method that we don't have to get there (to deactivate an account, say), and those with a real
difference. Where the harness couldn't write the records that a scenario starts with, only errors and headers count as real. A scenario with both is in the third. A step that the harness couldn't take counts as failed.

The harness forges session tokens as cocoon signs them (ES256, with a key file). Ours are HS256, as the reference's, so `run` gives conformance/run.sh a
copy of the harness that signs with COCOON_SESSION_SECRET.
"""

import argparse
import collections
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SCRATCH = pathlib.Path(os.environ.get("RIG_CONF", paths.WORK / "rig/conf"))
BINARY = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build")) / "target/debug/diamondback"
HARNESS = pathlib.Path(os.environ.get("HARNESS", paths.COCOON / "conformance"))
NAME = os.environ.get("RIG_NAME", "rig")  # of the pair. Another one needs its own four ports from $RIG_PORT on, and its own $RIG_CONF
STATE = SCRATCH / "home/state" / NAME


# A body that says with its last byte that it ends there, for uploads whose answer may begin early. conformance/egress/proxy/proxy.go
# has the same.
UPLOAD = """
type upload struct {
	io.ReadCloser
	left int64
}

func (u *upload) Read(b []byte) (int, error) {
	if u.left <= 0 {
		return 0, io.EOF
	}
	n, err := u.ReadCloser.Read(b)
	u.left -= int64(n)
	return n, err
}
"""


def patched():
    """A copy of cocoon's harness that forges tokens as we sign them, fills in our page of OAuth, and whose own proxy passes on an early answer whole."""
    copy = SCRATCH / "patched"
    commit = subprocess.run(["git", "-C", HARNESS, "log", "-1", "--format=%h"], check=True, capture_output=True, text=True).stdout.strip()
    shutil.rmtree(copy, ignore_errors=True)
    shutil.copytree(HARNESS, copy, symlinks=True)
    forge = copy / "forge.go"
    old = 'if s.Kind == "ref" {\n\t\tsecret := refSecret\n'
    text = forge.read_text()
    if text.count(old) != 1:
        sys.exit("forge.go has changed: look at patched() in conform.py")
    pair = (copy / "pair.sh").read_text()
    secret = re.search(r"COCOON_SESSION_SECRET=(\S+)", pair)[1]
    new = f'if s.Kind == "ref" || s.Kind == "cocoon" {{\n\t\tsecret := refSecret\n\t\tif s.Kind != "ref" {{\n\t\t\tsecret = "{secret}"\n\t\t}}\n'
    forge.write_text(text.replace(old, new))
    # Its stand-in for a browser answers cocoon's two pages. Ours is one, with the password in it (crates/server/OAUTH.md).
    pages = copy / "sequences_net.go"
    text = pages.read_text()
    for old, new in [
        ('map[bool]string{true: "accept", false: "reject"}[accept]', 'map[bool]string{true: "allow", false: "deny"}[accept]'),
        (
            'url.Values{"request_uri": {v["request_uri"]}, "did": {v[account+".did"]}, "accept_or_reject": {answer}}',
            'url.Values{"client_id": {c.id}, "request_uri": {v["request_uri"]}, "identifier": {v[account+".handle"]}, "password": {v[account+".password"]}, "answer": {answer}}',
        ),
    ]:
        if text.count(old) != 1:
            sys.exit("sequences_net.go has changed: look at patched() in conform.py")
        text = text.replace(old, new)
    pages.write_text(text)
    world = copy / "cmd/confnet/world.go"
    text, pass_on = world.read_text(), "\t\t\tp.ServeHTTP(rw, r)\n"
    if text.count(pass_on) != 1:
        sys.exit("cmd/confnet/world.go has changed: look at patched() in conform.py")
    world.write_text(text.replace(pass_on, "\t\t\tif r.ContentLength > 0 {\n\t\t\t\tr.Body = &upload{r.Body, r.ContentLength}\n\t\t\t}\n" + pass_on) + UPLOAD)
    git = ["git", "-C", copy, "-c", "user.name=rig", "-c", "user.email=rig@localhost", "-c", "core.hooksPath=/dev/null"]
    for command in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", f"cocoon {commit}, and our tokens and page"]):
        subprocess.run([*git, *command], check=True)
    return copy


def environment(store, settings=()):
    switches = "memory" + ("," + store if store else "")
    return os.environ | {
        "SCRATCH": str(SCRATCH),
        "CONF_NAME": NAME,
        "CONF_PORT": os.environ.get("RIG_PORT", "28200"),
        "COCOON_ENV": " ".join([f"DIAMONDBACK_MODEL_STORE={switches}", "DIAMONDBACK_RATE_LIMITS=false", *settings]),
    }


def run(name, store, settings, rest):
    if len([word for word in rest if (ROOT / f"conformance/milestones/{word}.txt").exists()]) > 1:
        sys.exit("conformance/run.sh takes one milestone and forgets the others: one run for each")
    out = SCRATCH / "runs" / name
    out.mkdir(parents=True, exist_ok=True)
    env = environment(store, settings) | {"HARNESS": str(patched())}
    for report in ("report.json", "report.txt"):
        (STATE / report).unlink(missing_ok=True)
        (out / report).unlink(missing_ok=True)
    with open(out / "log", "w") as log:
        code = subprocess.run([ROOT / "conformance/run.sh", "diff", BINARY, *rest], env=env, stdout=log, stderr=subprocess.STDOUT).returncode
    print(f"conformance/run.sh diff {' '.join(rest)}: exit {code}; {out}/log")
    if not (STATE / "report.json").exists():
        print((out / "log").read_text()[-3000:])
        sys.exit("no report")
    for report in ("report.json", "report.txt"):
        shutil.copy(STATE / report, out / report)
    shutil.copy(STATE / "logs/b.log", out / "server.log")
    (out / "stubs").write_text("\n".join(sorted(stubs())))
    (out / "missing").write_text("\n".join(sorted(missing())))
    commit = subprocess.run(["git", "-C", ROOT, "log", "-1", "--format=%h"], check=True, capture_output=True, text=True).stdout.strip()
    dirty = subprocess.run(["git", "-C", ROOT, "status", "--short", "crates", "tools"], capture_output=True, text=True).stdout.strip()
    meta = {"commit": commit + (" and changes" if dirty else ""), "at": time.strftime("%H:%M", time.gmtime()), "store": store, "settings": settings}
    # The model says so when it starts, the real store says nothing.
    meta["kind"] = "model" if "TEST STORE: in memory only" in (out / "server.log").read_text() else "real"
    (out / "meta.json").write_text(json.dumps(meta))


def stubs():
    """The methods whose handler does nothing but answer 501."""
    source = ROOT / "crates/server/src"
    empty = set()
    for path in source.glob("*.rt"):
        for name in re.findall(r"pub fn (\w+)\(_turn: &mut Turn\) -> Result<Done, Stop> \{\s*Err\(Fault::new\(501,", path.read_text()):
            empty.add(f"{path.stem}::{name}")
    routes = re.findall(r'"((?:com|app|chat)\.[\w.]+)"(?:(?!"(?:com|app|chat)\.).)*?\b(\w+::\w+),?\s*(?:\)|\})', (source / "route.rt").read_text(), re.S)
    # subscribeRepos answers so to whoever asks for no WebSocket. That is no stub.
    return {nsid for nsid, handler in routes if handler in empty and not handler.startswith("hose::")}


def missing():
    """The methods of a milestone that have no route at all."""
    wanted = {nsid for path in (ROOT / "conformance/milestones").glob("*.txt") for nsid in re.findall(r"^params/(com\.atproto\.\S+)", path.read_text(), re.M)}
    return wanted - set(re.findall(r'"(com\.atproto\.[\w.]+)"', (ROOT / "crates/server/src/route.rt").read_text()))


def read(name):
    """scenario -> its real differences, those of stubs, and steps that weren't compared."""
    folder = SCRATCH / "runs" / name
    report = json.loads((folder / "report.json").read_text())
    stub = set((folder / "stubs").read_text().split())
    # Whatever a request for one of these gets, a missing method is why.
    absent = set((folder / "missing").read_text().split()) if (folder / "missing").exists() else set()
    found = {step["Scenario"]: {"real": [], "stub": [], "lost": [], "steps": 0} for step in report["steps"]}
    entry = lambda scenario: found.setdefault(scenario, {"real": [], "stub": [], "lost": [], "steps": 0})  # noqa: E731
    for step in report["steps"]:
        entry(step["Scenario"])["steps"] += 1
    for one in report["findings"] or []:
        if one.get("allowed"):
            continue
        is_stub = one["endpoint"] in absent or one["endpoint"] in stub and one["path"] == "status" and one["b"].startswith("501 ")
        entry(one["scenario"])["stub" if is_stub else "real"].append((one["step"], one["endpoint"], one["path"], one["a"], one["b"]))
    for text in (report["skipped"] or []) + (report["broken"] or []):
        scenario, _, rest = text.partition(" / ")
        entry(scenario)["lost"].append(re.sub(r"\b(alice|bob|carol|dave)\w*@", r"\1@", rest))
    is_unfinished = any("refused a setup step" in text and "MethodNot" in text for text in (report["skipped"] or []) + (report["broken"] or []))
    for each in found.values():
        # The account couldn't be brought into this state, so what the steps in that state found is no news.
        states = {match[1] for lost in each["lost"] if (match := re.match(r"make \w+ (\w+): server b (?:refused a setup step: .*MethodNot|never)", lost))}
        if any("deletion mail: server b refused a setup step" in lost and "MethodNot" in lost for lost in each["lost"]):
            states.add("deletion mail")
        for one in [one for one in each["real"] if re.split(",", one[0])[0] in states]:
            each["real"].remove(one)
            each["stub"].append(one)
        # A list of all accounts shows the state of those of other scenarios too.
        if is_unfinished:
            for one in [one for one in each["real"] if one[1].endswith("sync.listRepos") and re.search(r"active|status", one[2])]:
                each["real"].remove(one)
                each["stub"].append(one)
        # Without its records a repository can't answer as the other one does. Only errors and headers still say something.
        if any(lost.startswith("seed") and "server b" in lost for lost in each["lost"]):
            for one in list(each["real"]):
                _, _, path, a, b = one
                is_answer = path == "status" and (a.startswith("2") or b.startswith("2") or "RecordNotFound" in b or "InvalidSwap" in b)
                if is_answer or (path.startswith("body.") and path not in ("body.message", "body.error", "body.didDoc")) or path == "order" or path.startswith("#"):
                    each["real"].remove(one)
                    each["stub"].append(one)
    return report, found


def group(entry):
    if entry["real"] or (entry["lost"] and not entry["stub"] and not any("MethodNotImplemented" in lost for lost in entry["lost"])):
        return "real"
    return "stub" if entry["stub"] or entry["lost"] else "pass"


def short(text, most=200):
    return text if len(text) <= most else text[:most] + "..."


def show(name):
    report, found = read(name)
    groups = collections.defaultdict(list)
    for scenario, entry in found.items():
        groups[group(entry)].append(scenario)
    print(f"{name}: {report['scenarios']} scenarios, {len(report['steps'])} steps in {report['seconds']:.0f} s")
    print(f"\n1. Pass ({len(groups['pass'])}):")
    for scenario in sorted(groups["pass"]):
        print(f"   {scenario} ({found[scenario]['steps']} steps)")
    print(f"\n2. Fail because of a stub or a missing method, and show no other difference ({len(groups['stub'])}):")
    for scenario in sorted(groups["stub"]):
        entry = found[scenario]
        print(f"   {scenario} ({entry['steps']} steps; {len(entry['stub'])} met a stub, {len(entry['lost'])} not compared)")
    print(f"\n3. Real differences ({len(groups['real'])}):")
    for scenario in sorted(groups["real"]):
        entry = found[scenario]
        print(f"   {scenario} ({entry['steps']} steps; {len(entry['real'])} differences, {len(entry['stub'])} met a stub, {len(entry['lost'])} not compared)")
    print("\nThe differences, with the steps where they are:")
    where = collections.defaultdict(list)
    for scenario, entry in found.items():
        for step, _, path, a, b in entry["real"]:
            where[path, a, b].append(f"{scenario} / {step}")
    for (path, a, b), places in sorted(where.items(), key=lambda it: -len(it[1])):
        print(f"\n   {path}   [{len(places)}]\n     reference: {short(a)}\n     ours:      {short(b)}")
        for place in places[:4]:
            print(f"     at {place}")
        if len(places) > 4:
            print(f"     and {len(places) - 4} more")
    lost = [f"{scenario} / {text}" for scenario, entry in found.items() if group(entry) == "real" for text in entry["lost"]]
    print(f"\nNot compared in group 3: {len(lost)}")
    for text in lost[:20]:
        print(f"   {short(text, 260)}")


def doubled(a, b):
    start = re.match(r'"(Invalid \S+ params: )', a)
    return bool(start) and b.startswith('"' + start[1] * 2)


# What we know about a difference: its cause, in words, and the crate where it is. The first that fits counts.
CAUSES = [
    (lambda s, step, path, a, b: doubled(a, b), "The message says \"Invalid X params: \" twice", "server"),
    (lambda s, step, path, a, b: path == "body.didDoc", "didDoc in an answer where the reference has none by default", "server"),
    (lambda s, step, path, a, b: "only supports GET and POST" in a, "Another message for PUT, DELETE and the like", "server"),
    (lambda s, step, path, a, b: path == "headers.allow", "An `Allow` header where the reference has none", "server"),
    (lambda s, step, path, a, b: path == "headers.vary" and "conditional" in step, "`Vary: Accept-Encoding` on a 304", "server"),
    (lambda s, step, path, a, b: step.startswith("DPoP scheme"), "Another error for the DPoP scheme", "server"),
    (lambda s, step, path, a, b: step == "content type malformed", "Another error for a Content-Type without a slash", "server"),
    (lambda s, step, path, a, b: path == "headers.content-encoding", "No gzip", "gzip, server"),
    (lambda s, step, path, a, b: s == "sync/archive" and step.startswith("since "), "getRepo with the current rev as `since` had the commit; the reference sends only the header", "the store's model"),
    (lambda s, step, path, a, b: "utf-8" in step.lower(), "A query value that isn't UTF-8 stays undecoded; the reference reads it with U+FFFD", "http, server"),
    (lambda s, step, path, a, b: path == "status" and '"echo":true' in str(a) and "Could not locate record" in str(b), "getRecord of a repository that isn't here: the reference asks the AppView", "server"),
    (lambda s, step, path, a, b: s == "sync/subscribe" and "cursor" in step, "A wrong cursor", "server"),
    (lambda s, step, path, a, b: s == "sync/subscribe" and step in ("POST", "plain GET"), "subscribeRepos asked for without a WebSocket", "server"),
]


def cause(scenario, one):
    step, endpoint, path, a, b = one
    for fits, words, owner in CAUSES:
        if fits(scenario, step, path, a, b):
            return words, owner
    plain = lambda text: re.sub(r"(com|app|chat)\.[\w.]+", "NSID", short(text, 70)).replace("|", "\\|").replace("`", "'")  # noqa: E731
    return f"{endpoint}, {path}: `{plain(a)}` is `{plain(b)}`", "?"


def table(names):
    """Those of M1, then the word M2 and those of M2."""
    first, _, second = " ".join(names).partition(" M2 ")
    lines = [
        "# Conformance results",
        "",
        "Written by `tools/rig/conform.py table`. Each run compares the server, compiled by rustc, with the reference PDS in cocoon's harness, on the scenarios of a milestone.",
        "The store is the model in memory. The last two columns run the same scenarios again: with the model often cold and in conflict, and on the real store with its",
        "files. They say how many steps differ from the run on the model. Rattle's own compiler has made none of these servers.",
        "The harness's own check of the pair fails for our side at one thing, that a client can sign in with OAuth (two steps). That is off without DIAMONDBACK_OAUTH, and neither milestone looks at it.",
        '"Unwritten": the scenario fails only for want of a handler, or because the harness needs a method that we don\'t have to set it up. "Real": it has a difference of',
        "its own. Many of those meet unwritten parts too, so more may be behind them. Counts are of scenarios.",
    ]
    for title, runs in (("M1", first.split()), ("M2: accounts that move, mail, identity, administration", second.split())):
        if runs:
            lines += ["", f"# {title}", "", *milestone(runs)]
    (ROOT / "conformance/RESULTS.md").write_text("\n".join([*lines, ""]))
    print("\n".join(lines))


def milestone(names):
    lines = [
        "| Run | Commit | Pass | Unwritten | Real | Of | With a store that is often cold | On the real store |",
        "|---|---|---|---|---|---|---|---|",
    ]
    rounds = []
    for name in names:
        folder = SCRATCH / "runs" / name
        report, found = read(name)
        groups = {scenario: group(entry) for scenario, entry in found.items()}
        count = collections.Counter(groups.values())
        meta = json.loads((folder / "meta.json").read_text())
        cold, real = "-", "-"
        if (SCRATCH / "runs" / f"{name}-cold" / "report.json").exists():
            cold = f"{len(changes(name, name + '-cold'))} changes"
        if (SCRATCH / "runs" / f"{name}-real" / "report.json").exists():
            kind = json.loads((SCRATCH / "runs" / f"{name}-real" / "meta.json").read_text()).get("kind")
            if kind != "real":
                sys.exit(f"{name}-real ran on the {kind} store")
            passes = sum(group(entry) == "pass" for entry in read(name + "-real")[1].values())
            real = f"{passes} pass, {len(changes(name, name + '-real'))} changes"
        lines.append(f"| {name} | {meta['commit']} | {count['pass']} | {count['stub']} | {count['real']} | {len(groups)} | {cold} | {real} |")
        rounds.append((name, groups, found))
    lines += ["", "## From one run to the next", ""]
    for (before, old, _), (after, new, _) in zip(rounds, rounds[1:]):
        won = sorted(scenario for scenario in new if new[scenario] == "pass" and old.get(scenario) != "pass")
        lost = sorted(scenario for scenario in old if old[scenario] == "pass" and new.get(scenario, "pass") != "pass")
        gone = sorted(old.keys() - new.keys())
        lines.append(f"- {before} to {after}: from pass to fail: {', '.join(lost) or 'none'}. Now pass: {', '.join(won) or 'none'}." + (f" No longer in the list: {len(gone)}." if gone else ""))
    name, groups, found = rounds[-1]
    hits, steps, owners = collections.defaultdict(set), collections.Counter(), {}
    for scenario, entry in found.items():
        for one in entry["real"]:
            words, owner = cause(scenario, one)
            hits[words].add(scenario)
            steps[words] += 1
            owners[words] = owner
        if group(entry) == "real" and not entry["real"]:
            hits["The harness couldn't take a step, and no unwritten part explains it"].add(scenario)
            owners["The harness couldn't take a step, and no unwritten part explains it"] = "?"
    lines += ["", f"## Causes of the real differences in {name}", "", "| Scenarios | Steps | Cause | Crate |", "|---|---|---|---|"]
    for words in sorted(hits, key=lambda words: (-len(hits[words]), -steps[words], words)):
        lines.append(f"| {len(hits[words])} | {steps[words]} | {words} | {owners[words]} |")
    if not hits:
        lines.append("| 0 | 0 | none | - |")
    causes = collections.defaultdict(set)
    for words, scenarios in hits.items():
        for scenario in scenarios:
            causes[scenario].add(words)
    if single := [scenario for scenario in causes if len(causes[scenario]) == 1 and not found[scenario]["stub"] and not found[scenario]["lost"]]:
        by = collections.Counter(next(iter(causes[scenario])) for scenario in single)
        lines += ["", "Scenarios that would pass with this one repaired: " + "; ".join(f"{count} with \"{words}\"".replace('""', '"') for words, count in by.most_common()) + "."]
    for kind, title in (("pass", "Pass"), ("stub", "Unwritten"), ("real", "Real")):
        chosen = sorted(scenario for scenario in groups if groups[scenario] == kind)
        lines += ["", f"## {title} in {name}: {len(chosen)}", "", (", ".join(chosen) or "none") + "."]
    # A pass isn't "the same": these differences are meant, and conformance/allow.yaml has the reason for each kind.
    allowed = collections.Counter(one["allowed"] for one in read(name)[0]["findings"] or [] if one.get("allowed"))
    lines += ["", f"## Accepted differences in {name}: {sum(allowed.values())}", "", "A scenario passes with these. conformance/allow.yaml says why each kind is meant.", ""]
    lines += ["| Count | Kind |", "|---|---|"] + [f"| {count} | {kind} |" for kind, count in allowed.most_common()]
    folder = SCRATCH / "runs" / name
    absent = set((folder / "missing").read_text().split()) if (folder / "missing").exists() else set()
    absent &= {scenario.partition("/")[2] for scenario in groups}
    lines += ["", f"Methods that are missing: {', '.join(sorted({*absent, *(folder / 'stubs').read_text().split()})) or 'none'}."]
    return lines


def changes(name, other):
    """What went another way for our server in the two runs."""
    out = []
    answers = []
    for each in (name, other):
        report, found = read(each)
        seen = collections.defaultdict(list)
        for step in report["steps"]:
            seen[step["Scenario"], step["Step"]].append((step["StatusB"], step["Differs"]))
        answers.append((seen, found))
    (one, found), (two, found_too) = answers
    for key in sorted(one.keys() | two.keys()):
        if one.get(key) != two.get(key):
            out.append(f"   {' / '.join(key)}: {one.get(key)} in {name}, {two.get(key)} in {other} (our status, whether it differs from the reference)")
    for scenario in sorted(found.keys() | found_too.keys()):
        before, after = found.get(scenario), found_too.get(scenario)
        for kind in ("real", "lost"):
            a, b = set(before[kind] if before else []), set(after[kind] if after else [])
            for one_more in sorted(b - a, key=str):
                out.append(f"   {scenario}: only in {other}: {short(str(one_more), 400)}")
            for one_less in sorted(a - b, key=str):
                out.append(f"   {scenario}: only in {name}: {short(str(one_less), 400)}")
    return out


def against(name, other):
    out = changes(name, other)
    print("\n".join([*out, f"{name} and {other}: {len(out)} differences between the runs"]))
    for each in (name, other):
        chance = re.findall(r"TEST STORE: (\w+) by chance (\d+) times", (SCRATCH / "runs" / each / "server.log").read_text())
        print(f"   {each}: " + (", ".join(f"at least {times} times {what} by chance" for what, times in dict(chance).items()) or "no Cold or Conflict by chance"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["run", "read", "table", "stop"])
    parser.add_argument("name", nargs="?")
    parser.add_argument("--store", default="")
    parser.add_argument("--set", action="append", default=[], dest="settings")
    parser.add_argument("--against")
    args, rest = parser.parse_known_args()
    if args.what == "stop":
        sys.exit(subprocess.run([ROOT / "conformance/run.sh", "stop"], env=environment("")).returncode)
    if not args.name:
        parser.error("which run?")
    if args.what == "table":
        return table([args.name, *rest])
    if args.what == "run":
        run(args.name, args.store, args.settings, rest)
    if args.against:
        against(args.against, args.name)
    else:
        show(args.name)


if __name__ == "__main__":
    main()
