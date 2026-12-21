#!/usr/bin/env python3
"""Writes what zlib makes of ../inputs, for our decoder, in the format of bodies.mjs, and CRC-32s of lengths up to 1400.

    python3 streams.py > ../zlib.txt
    python3 streams.py crc > ../crc32.txt
"""

import base64
import pathlib
import sys
import zlib

INPUTS = pathlib.Path(__file__).parent.parent / "inputs"


def noise(count):
    state, found = 1, bytearray()
    for _ in range(count):
        state = (state * 6364136223846793005 + 1442695040888963407) % 2**64
        found.append(state >> 40 & 255)
    return bytes(found)


def crcs():
    """Each line: where in `noise` the data starts, its length, and the CRC."""
    data = noise(100_100)
    for n in [*range(0, 1400), 2047, 2048, 2049, 4096, 9999, 16384, 65535, 65536, 99_999]:
        for start in (0, 1 + n % 63):
            print(start, n, f"{zlib.crc32(data[start : start + n]):08x}")


def streams():
    for path in sorted(INPUTS.iterdir()):
        content = path.read_bytes()
        for wbits, name in ((31, "gzip"), (15, "deflate"), (-15, "raw")):
            for level in (1, 4, 6, 9) if len(content) < 5000 else (6,):
                packer = zlib.compressobj(level, zlib.DEFLATED, wbits)
                body = packer.compress(content) + packer.flush()
                print(name, len(content), base64.b64encode(body).decode(), "#", len(content), f"{zlib.crc32(content):08x}")
        # In pieces with a flush after each.
        packer, body = zlib.compressobj(6, zlib.DEFLATED, 31), b""
        for at in range(0, len(content), 700):
            body += packer.compress(content[at : at + 700]) + packer.flush(zlib.Z_SYNC_FLUSH if at % 1400 else zlib.Z_FULL_FLUSH)
        body += packer.flush()
        print("gzip", len(content), base64.b64encode(body).decode(), "#", len(content), f"{zlib.crc32(content):08x}")


crcs() if sys.argv[1:] == ["crc"] else streams()
