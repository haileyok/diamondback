"""Puts what the benchmark printed side by side.

    table.py OURS.tsv [OTHER.tsv]

Each file may have several rounds. `ns` is the median of the rounds' medians, and the quartiles are the lowest first and the highest
third one. The ratio is the other's time divided by ours.
"""

import collections
import statistics
import sys
from pathlib import Path


def read(path):
    rounds = collections.defaultdict(list)
    for line in Path(path).read_text().splitlines():
        _, way, name, step, *numbers = line.split("\t")
        rounds[way, name, step].append(numbers)
    rows = {}
    for key, them in rounds.items():
        median = statistics.median(float(it[0]) for it in them)
        low, high = min(float(it[1]) for it in them), max(float(it[2]) for it in them)
        rows[key] = (median, f"{low:.0f}-{high:.0f}", them[0][3], them[0][4])
    return rows


ours = read(sys.argv[1])
other = read(sys.argv[2]) if len(sys.argv) > 2 and Path(sys.argv[2]).exists() else {}
print(f"{'':13}{'':12}{'':8}{'ns':>8}{'quartiles':>16}{'allocs':>8}{'bytes':>9}{'other':>9}{'quartiles':>18}{'ratio':>7}")
for key, (median, spread, count, size) in ours.items():
    line = f"{key[0]:13}{key[1]:12}{key[2]:8}{median:>8.0f}{spread:>16}{count:>8}{size:>9}"
    if key in other:
        line += f"{other[key][0]:>9.0f}{other[key][1]:>18}{other[key][0] / median:>7.1f}"
    print(line)
