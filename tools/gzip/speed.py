"""Puts what speed.rs and speed.go print into a table."""

import re
import sys

kinds = {}
for line in sys.stdin:
    kind, who, length, nanos, size = line.split()
    kinds.setdefault(kind, {})[who] = int(length), int(nanos), int(size)
print(f"{'':10} {'bytes':>6}" + "".join(f" | {who:>7}: us  us/KB   out" for who in next(iter(kinds.values()))))
for kind in sorted(kinds, key=lambda kind: (int(re.search(r"(\d+)k", kind)[1]), kind)):
    results = kinds[kind]
    length = next(iter(results.values()))[0]
    ours = results["ours"]
    row = f"{kind:10} {length:6}"
    for _, nanos, size in results.values():
        # All kinds have as many files, so sizes compare as shares of ours.
        row += f" | {nanos / 1000:11.2f} {nanos / length * 1.024:6.2f} {size / ours[2]:4.2f}x"
    print(row)
