#!/usr/bin/env python3
"""Finds the offsets in crates/gzip/src/crc32.rt.

    sparse.py GAP TERMS

A multiple of CRC-32's polynomial that is a sum of few powers of x^8 lets a byte be moved to a few later places. It
prints the lowest degrees for TERMS terms (5, 6 or 7) of which the two highest are at least GAP bytes apart.
"""

import itertools
import sys

POLYNOMIAL = 0x104C11DB7


def powers(count):
    found, value = [], 1
    for _ in range(count):
        found.append(value)
        for _ in range(8):
            value <<= 1
            if value >> 32:
                value ^= POLYNOMIAL
    return found


def main():
    gap, terms = int(sys.argv[1]), int(sys.argv[2])
    most = gap + {5: 700, 6: 330, 7: 190}[terms]
    x = powers(most)
    pairs = {}
    low = most - gap
    for i, j in itertools.combinations(range(1, low), 2):
        pairs.setdefault(x[i] ^ x[j], []).append((i, j))
    shown = 0
    for degree in range(gap + 3, most):
        found = set()
        want = x[0] ^ x[degree]
        lower = range(1, degree - gap + 1)
        if terms == 5:
            starts = (((k,), x[k]) for k in lower)
        elif terms == 6:
            starts = (((i, j), x[i] ^ x[j]) for i, j in itertools.combinations(lower, 2))
        else:
            starts = (((i, j, k), x[i] ^ x[j] ^ x[k]) for i, j, k in itertools.combinations(lower, 3))
        for some, value in starts:
            for pair in pairs.get(want ^ value, ()):
                if pair[1] <= degree - gap and not set(pair) & set(some):
                    found.add(tuple(sorted(some + pair)))
        for places in sorted(found):
            offsets = [degree - at for at in reversed((0, *places))]
            assert len(set(offsets)) == terms - 1
            total = x[degree]
            for offset in offsets:
                total ^= x[degree - offset]
            assert total == 0
            print(offsets, flush=True)
            shown += 1
        if shown >= 3:
            return


main()
