"""Turns vectors/codec into AnTT: for each vector, that a spec's encoder gives those bytes, by `refl`.

    examples.py CRATE [LARGEST] > Examples.antt

A spec that antt computes to what other implementations wrote is a spec of the same format. The vectors longer than LARGEST
bytes (400 if it isn't given) are left out.
"""

import base64
import pathlib
import sys

VECTORS = pathlib.Path(__file__).resolve().parents[2] / "vectors/codec"
CODECS = {0x71: "DagCbor", 0x55: "Raw"}


def lines(name):
    return [line.split(" ") for line in (VECTORS / f"{name}.txt").read_text().splitlines() if line and line[0] != "#"]


def numbers(them):
    return "[ " + ", ".join(map(str, them)) + " ]" if len(them) else "[]"


def cid(text):
    them = base64.b32decode(text[1:].upper() + "=" * (-len(text[1:]) % 8))
    return f"(record {{ codec = {CODECS[them[1]]}; digest = {numbers(them[4:])} }})"


class Values:
    """Reads the notation that values.txt explains, and writes it as the spec's data."""

    def __init__(self, text):
        self.text, self.at = text, 0

    def until(self, stops):
        start = self.at
        while self.at < len(self.text) and self.text[self.at] not in stops:
            self.at += 1
        return self.text[start : self.at]

    def series(self, end, one, last):
        self.at += 1
        them = []
        while self.text[self.at] != end:
            if self.text[self.at] == ",":
                self.at += 1
            them.append(one())
        self.at += 1
        return "".join(f"({it} " for it in them) + last + ")" * len(them)

    def entry(self):
        self.at += 1
        key = bytes.fromhex(self.until(":"))
        self.at += 1
        return f"entry_then {numbers(key)} {self.value()}"

    def value(self):
        kind = self.text[self.at]
        if kind == "[":
            return f"(Array {self.series(']', lambda: 'value_then ' + self.value(), 'no_values')})"
        if kind == "{":
            return f"(Map {self.series('}', self.entry, 'no_entries')})"
        self.at += 1
        rest = self.until(",]}")
        if kind in "ntf":
            return {"n": "Null", "t": "(Bool true)", "f": "(Bool false)"}[kind]
        if kind == "i":
            n = int(rest)
            return f"(Int (pos {n}))" if n >= 0 else f"(Int (negsuc {-1 - n}))"
        if kind == "l":
            return f"(Link {cid(rest)})"
        return f"({'Text' if kind == 's' else 'Bytes'} {numbers(bytes.fromhex(rest))})"


def encoding(largest):
    uses = """from Rattle.encoding.specs use base32, base58, base64, base64url, hex, varint
from std.List use [], ◌∷◌
from std.Path use refl, ◌≡◌
from text.TextBytes use bytes"""
    claims = [f"varint {n} ≡ {numbers(bytes.fromhex(it))}" for n, it in lines("varints") if n != "-"]
    for row in lines("bases"):
        them, *texts = (it[1:] for it in row)
        if len(them) <= 2 * largest:
            given = numbers(bytes.fromhex(them))
            for name, text in zip(("hex", "base32", "base64", "base64url", "base58"), [them, *texts]):
                claims.append(f'{name} {given} ≡ bytes "{text}"')
    return uses, claims


def cbor(largest):
    uses = """from Rattle.cbor.specs use
    Array, Bool, Bytes, DagCbor, Int, Link, Map, Null, Raw, Text, cid_of, cid_text, encode, entry_then, no_entries, no_values,
    value_then
from RattleIntegers.Integer use negsuc, pos
from std.Bool use false, true
from std.List use [], ◌∷◌
from std.Path use refl, ◌≡◌
from text.TextBytes use bytes"""
    claims = []
    for it, value in lines("values"):
        if len(it) <= 2 * largest:
            claims.append(f"encode {Values(value).value()} ≡ {numbers(bytes.fromhex(it))}")
    for it, text in lines("reference"):
        claims.append(f'cid_text (cid_of DagCbor {numbers(bytes.fromhex(it))}) ≡ bytes "{text}"')
    return uses, claims


def car(largest):
    uses = """from Rattle.car.specs use file
from Rattle.cbor.specs use DagCbor, Raw
from std.List use [], ◌∷◌
from std.Path use refl, ◌≡◌"""
    claims = []
    for it, roots, blocks in lines("cars") + lines("reference-cars"):
        if len(it) <= 2 * largest:
            roots = [cid(root) for root in roots[1:-1].split(",") if root]
            blocks = [block.split("=") for block in blocks[1:-1].split(",") if block]
            blocks = [f"({cid(its_cid)}, {numbers(bytes.fromhex(content))})" for its_cid, content in blocks]
            claims.append(f"file {numbers(roots)} {numbers(blocks)} ≡ {numbers(bytes.fromhex(it))}")
    return uses, claims


uses, claims = {"encoding": encoding, "cbor": cbor, "car": car}[sys.argv[1]](int((sys.argv + [400])[2]))
print(uses)
for i, claim in enumerate(dict.fromkeys(claims)):
    # SHA-256's padding is a `replicate`, which doesn't unfold by itself.
    unfolding = "unfolding native.List.replicate\n" if "cid_of" in claim else ""
    print(f"\nexample_{i} : {claim}\n{unfolding}example_{i} = refl")
