#!/usr/bin/env python3
"""Compares two builds from the driver's output: compare.py RAW.json

Both were asked in every round, so each round gives a ratio of its own, and what the machine did meanwhile matters less than in the times themselves.
A change is one if the middle half of the ratios is clearly away from 1; a build against itself had medians from 0.93 to 1.03.
"""

import json
import statistics
import sys

samples = [sample for sample in json.load(open(sys.argv[1]))["samples"] if sample["round"] > 0]
for kind in sorted({sample["kind"] for sample in samples}):
    before, after = ({s["round"]: s["cpu_us"] for s in samples if (s["kind"], s["server"]) == (kind, name)} for name in ("before", "after"))
    ratios = sorted(after[i] / before[i] for i in before)
    middle = f"{ratios[len(ratios) // 4]:.2f} to {ratios[3 * len(ratios) // 4]:.2f}"
    times = f"{statistics.median(before.values()):10.1f} -> {statistics.median(after.values()):10.1f} us"
    print(f"{kind:30} {times}   times {statistics.median(ratios):.2f}, middle half {middle}")
