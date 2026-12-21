#!/usr/bin/env python3
"""Finds the code lengths in crates/gzip/src/ready.rt.

    train.py FOLDER

FOLDER is what answers.mjs wrote. It counts the symbols of a greedy search in answers of up to 4 KB, each kind with its
weight, adds a little for every symbol so that each gets a code, and prints the lengths of Huffman's codes for that. An
annealing search over the lengths, which also counted the header's bits, found nothing that was 0.1% better.
"""

import bisect
import heapq
import pathlib
import sys

WEIGHTS = {"describe": 1, "record-long": 3, "session": 3, "posts-3": 1.5, "likes-10": 0.7}
LENGTHS = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258]
DISTANCES = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
             8193, 12289, 16385, 24577]


def count(data, near, far):
    seen, at = {}, 0
    while at < len(data):
        key = data[at : at + 5]
        before = seen.get(key)
        seen[key] = at
        if before is None or len(key) < 5:
            near[data[at]] += 1
            at += 1
            continue
        n = 5
        while n < 258 and at + n < len(data) and data[at + n] == data[before + n]:
            n += 1
        near[256 + bisect.bisect_right(LENGTHS, n)] += 1
        far[bisect.bisect_right(DISTANCES, at - before) - 1] += 1
        at += n
    near[256] += 1


def lengths_for(weights, most):
    """Huffman's lengths. While one is too long, the weights are made more alike."""
    while True:
        heap = [(weight, i, [i]) for i, weight in enumerate(weights)]
        heapq.heapify(heap)
        lengths, made = [0] * len(weights), len(weights)
        while len(heap) > 1:
            (a, _, left), (b, _, right) = heapq.heappop(heap), heapq.heappop(heap)
            for symbol in left + right:
                lengths[symbol] += 1
            heapq.heappush(heap, (a + b, made, left + right))
            made += 1
        if max(lengths) <= most:
            assert sum(2 ** (most - n) for n in lengths) == 2**most
            return lengths
        weights = [weight / 2 + sum(weights) / 2 ** (most + 2) for weight in weights]


def main():
    near, far = [0.002] * 286, [0.01] * 30
    for kind, weight in WEIGHTS.items():
        files = sorted(pathlib.Path(sys.argv[1], kind).iterdir())
        n, f = [0] * 286, [0] * 30
        for file in files:
            count(file.read_bytes(), n, f)
        for sums, more in ((near, n), (far, f)):
            for i, value in enumerate(more):
                sums[i] += value * weight / len(files)
    lengths = lengths_for(near, 13) + lengths_for(far, 9)
    line = "   "
    for length in lengths:
        if len(line) + len(f" {length},") > 120:
            print(line)
            line = "   "
        line += f" {length},"
    print(line)


main()
