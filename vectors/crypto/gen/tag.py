"""vectors/crypto/tag.txt: the keyed tag of crates/hash, computed from its description with Python's numbers and hashlib.

    python3 -I tag.py > ../tag.txt

A line is `tag RANDOM TEXT TAG` in hex, with `-` for no bytes, or `long RANDOM BYTE COUNT TAG` for a text of one byte over and over.
"""

import hashlib
import random

PRIME = 2**61 - 1


def tag(key, text):
    first, second = (int.from_bytes(key[i : i + 8], "little") % (PRIME - 2) + 2 for i in (0, 8))
    words = [int.from_bytes(text[i : i + 7], "little") for i in range(0, len(text), 7)] + [len(text)]
    sums = [sum(word * pow(point, len(words) - 1 - i, PRIME) for i, word in enumerate(words)) % PRIME for point in (first, second)]
    return hashlib.sha256(key[16:] + b"".join(one.to_bytes(8, "little") for one in sums)).digest()


def main():
    chance = random.Random(61)
    keys = [bytes(48), bytes([255]) * 48, (PRIME - 3).to_bytes(8, "little") + (PRIME - 2).to_bytes(8, "little") + bytes(range(32))]
    print("# Written by gen/tag.py")
    show = lambda text: text.hex() or "-"
    for size in [*range(0, 72), 111, 112, 113, 119, 120, 168, 175, 1000, 4097]:
        key = keys[size % 7] if size % 7 < 3 else chance.randbytes(48)
        for text in (chance.randbytes(size), bytes(size), bytes([255]) * size):
            print("tag", key.hex(), show(text), tag(key, text).hex())
    # Points at which the sum of one word and its length is just at the prime, or a little more, before the last reduction: at random that
    # happens once in 2^60 texts.
    for more in (-1, 0, 1, 2, 6):
        text = chance.randbytes(7)
        point = (more - 7) * pow(int.from_bytes(text, "little"), -1, PRIME) % PRIME
        key = (point - 2).to_bytes(8, "little") * 2 + chance.randbytes(32)
        print("tag", key.hex(), show(text), tag(key, text).hex())
    for byte, count in ((0, 1_000_000), (255, 999_999)):
        for key in (keys[1], chance.randbytes(48)):
            print("long", key.hex(), byte, count, tag(key, bytes([byte]) * count).hex())


main()
