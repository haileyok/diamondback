#!/usr/bin/env python3
"""Compares builds from the driver's output: compare.py [--base NAME] RAW.json...

All were asked in every round, so each round gives a ratio of its own, and what the machine did meanwhile matters less than in the times themselves. Without --base the first server
is what the others are compared with. A change is one if the middle half of the ratios is clearly away from 1; a build against itself had medians from 0.93 to 1.03.
"""

import argparse
import json
import statistics

parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument("--base")
parser.add_argument("raw", nargs="+")
options = parser.parse_args()
samples = [(sample | {"round": (path, sample["round"])}) for path in options.raw for sample in json.load(open(path))["samples"] if sample["round"] > 0]
names = list(dict.fromkeys(sample["server"] for sample in samples))
base = options.base or ("before" if "before" in names else names[0])
names.remove(base)
for kind in sorted({sample["kind"] for sample in samples}):
    of = {name: {s["round"]: s["cpu_us"] for s in samples if (s["kind"], s["server"]) == (kind, name)} for name in [base, *names]}
    line = f"{kind:42} {base} {statistics.median(of[base].values()):10,.1f} us" if of[base] else f"{kind:42} {base} hasn't it"
    for name in names:
        if not of[name]:
            continue
        line += f"   {name} {statistics.median(of[name].values()):10,.1f}"
        if ratios := sorted(of[name][i] / of[base][i] for i in of[name] if i in of[base]):
            line += f", times {statistics.median(ratios):.2f} ({ratios[len(ratios) // 4]:.2f} to {ratios[3 * len(ratios) // 4]:.2f})"
    print(line)
