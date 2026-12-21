#!/usr/bin/env python3
"""written.py FOLDER: zlib decodes what crates/gzip wrote, NAME.gz to NAME, and NAME.parts so far at each part's end."""

import pathlib
import sys
import zlib

folder = pathlib.Path(sys.argv[1])
members = sorted(folder.glob("*.gz"))
for path in members:
    decoder = zlib.decompressobj(31)
    assert decoder.decompress(path.read_bytes()) == path.with_suffix("").read_bytes(), path
    assert decoder.eof and not decoder.unused_data, path

decoders = {}
ends = [line.split() for line in (folder / "ends").read_text().splitlines()]
for name, end, length in ends:
    data = (folder / (name + ".parts")).read_bytes()
    decoder, at, so_far = decoders.setdefault(name, [zlib.decompressobj(31), 0, b""])
    so_far += decoder.decompress(data[at : int(end)])
    decoders[name][1:] = [int(end), so_far]
    assert so_far == (folder / name).read_bytes()[: int(length)], (name, end)
for name, (decoder, at, _) in decoders.items():
    assert decoder.decompress((folder / (name + ".parts")).read_bytes()[at:]) == b""
    assert decoder.eof and not decoder.unused_data, name
print(f"zlib decodes {len(members)} members to what went in, and all that was sent at the end of each of {len(ends)} parts")
