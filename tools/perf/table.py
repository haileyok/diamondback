#!/usr/bin/env python3
"""Makes the tables for docs/PERFORMANCE.md from what the driver wrote.

    table.py [--trend] RAW.json...

Several files are several runs, each with servers of its own: their rounds are put together. For each kind and server there is the median of the rounds
and, in brackets, the least and the most. "Times less" compares the medians with those of the last server, and in brackets the last one's worst round with their best
and the other way round. Two builds of ours, from rustc and from Rattle, are "within the noise" where their ranges overlap. --trend shows the medians of each round, also of those that only warm up.
"""

import json
import statistics
import sys

paths = [word for word in sys.argv[1:] if word != "--trend"]
runs = [json.load(open(path)) for path in paths]
everything = [sample for run in runs for sample in run["samples"] or []]
samples = [sample for sample in everything if sample["round"] > 0]
windows = [window for run in runs for window in run["load"] or []]
# The one that the others are compared with comes last: `now`, or what several.sh or run.sh has called it.
KNOWN = ["reference", "cocoon", "old", "main", "diamondback", "rattle", "now"]
names = list(dict.fromkeys(name for run in runs for name in run["whole_cpu_s"]))
names.sort(key=lambda name: KNOWN.index(name) if name in KNOWN else len(KNOWN) - 1)
ORDER = """createRecord|putRecord|deleteRecord|applyWrites of 10|applyWrites of 200|createRecord, 16 clients|getRecord|getRecord, 16 clients|listRecords of 100|listRecords of 100, compressed
describeRepo|resolveHandle|getLatestCommit|getRepo of 10,000 records|getRepo of 10,000 records, one commit each|getRepo of 10,000 records, mixed
getRepo after a write|getRepo after a write, one commit each|getRepo after a write, mixed|getBlob of 100 KB|listBlobs of 500|uploadBlob of 1 MB
getSession|getSession, OAuth with DPoP|getPreferences|putPreferences|a request to the AppView|refreshSession, few sessions|refreshSession, many sessions|createSession|commit to 1 consumer
commit to 100 consumers|commit to 1,000 consumers|commit of 16 clients to 100 consumers|catch-up, per commit"""
kinds = [kind for kind in ORDER.replace("\n", "|").split("|") if any(sample["kind"] == kind for sample in samples)]
missing = {sample["kind"] for sample in samples} - set(kinds)
assert not missing, f"ORDER doesn't have {missing}"


def number(value):
    return f"{value:,.0f}" if value >= 100 else f"{value:.1f}" if value >= 10 else f"{value:.2f}"


def spread(values):
    if not values:
        return "–"
    return f"{number(statistics.median(values))} ({number(min(values))}–{number(max(values))})"


def of(server, kind, key="cpu_us"):
    return [sample[key] for sample in samples if sample["server"] == server and sample["kind"] == kind]


def table(head, rows):
    widths = [max(len(row[i]) for row in [head, *rows]) for i in range(len(head))]
    line = lambda row: "| " + " | ".join(text.ljust(width) for text, width in zip(row, widths)) + " |"  # noqa: E731
    print(line(head), "|" + "|".join("-" * (width + 2) for width in widths) + "|", *map(line, rows), "", sep="\n")


def requests():
    rows = []
    both = "rattle" in names and "diamondback" in names
    others = [name for name in names[:-1] if not both or name != "diamondback"]
    for kind in kinds:
        ours = of(names[-1], kind)
        row = [kind] + [spread(of(name, kind)) for name in names]
        for name in others:
            theirs = of(name, kind)
            if not theirs or not ours:
                row.append("–")
                continue
            row.append(f"{statistics.median(theirs) / statistics.median(ours):.1f} ({min(theirs) / max(ours):.1f}–{max(theirs) / min(ours):.1f})")
        if both:
            theirs = of("diamondback", kind)
            is_noise = min(ours) <= max(theirs) and min(theirs) <= max(ours)
            row.append("within the noise" if is_noise else f"{statistics.median(ours) / statistics.median(theirs):.2f} times")
        rows.append(row)
    table(["CPU per request, us", *names] + [f"{name}: times less" for name in others] + ["Rattle's build against rustc's"] * both, rows)

    rows = []
    for kind in kinds:
        row = [kind]
        for name in names:
            system, user = sum(of(name, kind, "system_ms")), sum(of(name, kind, "user_ms"))
            # The kernel's clock for this has steps of 10 ms, so a few of them say nothing.
            row.append(f"{100 * system / (system + user):.0f}%" if system + user >= 200 else "")
        for key in ("wall_us", "bytes"):
            row += [number(statistics.median(of(name, kind, key))) if of(name, kind) else "–" for name in names]
        rows.append(row + [number(statistics.median(of(names[-1], kind, "side_us") or [0]))])
    head = [f"{name}: {what}" for what in ("in the kernel", "wall, us", "bytes") for name in names]
    table(["Beside it", *head, "slot, us"], rows)


def trend():
    for name in names:
        rounds = sorted({sample["round"] for sample in everything})
        rows = []
        for kind in kinds:
            at = lambda i: [s["cpu_us"] for s in everything if (s["server"], s["kind"], s["round"]) == (name, kind, i)]  # noqa: E731, B023
            rows.append([kind] + [number(statistics.median(at(i))) for i in rounds])
        table([name] + [str(i) for i in rounds], rows)


def load():
    """CPU from the windows with many askers, since one asker is lost beside the writers; waiting from those with one."""
    rows = []
    median = statistics.median
    for name in names:
        for ask in dict.fromkeys(window["ask"] for window in windows):

            def of(beside, has_askers, has_writers):
                return [w for w in windows if (w["server"], w["ask"], w["beside"], w["askers"] > 0, w["writers"] > 0) == (name, ask, beside, has_askers, has_writers)]

            if not of(64, True, True):
                continue
            # Each window with both is compared with the writers alone of the same round, a moment before it.
            price = {w["round"]: w["cpu_us"] / w["written"] for w in of(64, False, True)}
            rest = [(w["cpu_us"] - w["written"] * price[w["round"]]) / w["asked"] for w in of(64, True, True)]
            waits = [f"{number(median([w['ask_p50_us'] for w in ws]))} / {number(median([w['ask_p99_us'] for w in ws]))}" for ws in (of(1, True, False), of(1, True, True))]
            busy = of(1, True, True)
            rows.append(
                [name, ask, spread([w["cpu_us"] / w["asked"] for w in of(64, True, False)]), spread(rest), spread(list(price.values())), *waits]
                + [number(median([w["write_p50_us"] for w in busy])), f"{median([w['written'] / w['seconds'] for w in busy]):,.0f}"]
            )
    head = "server|asked for|CPU us, no writers|CPU us beside 8 writers|CPU us of a write|waits us, no writers: half / 99%|beside 8 writers|a write waits us|writes/s"
    table(head.split("|"), rows)


if "--trend" in sys.argv:
    trend()
elif samples:
    requests()
if windows:
    load()
machine = [value for run in runs for value in run.get("machine_load") or []]
if machine:
    print(f"The machine's load at the end of the rounds, with 48 threads: {spread(machine)}")
for name in names:
    idle, memory, whole = ([run[key][name] for run in runs if name in run[key]] for key in ("idle_us_per_s", "resident_kb", "whole_cpu_s"))
    print(f"{name}: idle {spread(idle)} us of CPU per second, {spread([kb / 1024 for kb in memory])} MB resident, {spread(whole)} s of CPU in all")
