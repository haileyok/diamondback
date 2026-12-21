#!/usr/bin/env python3
"""Writes the table of grapheme classes from the Unicode Character Database, for the program and for its specs.

    graphemes.py DIR > crates/lexicon/src/grapheme_ranges.rt
    graphemes.py --specs DIR > crates/lexicon/specs/GraphemeRuns.antt

DIR holds GraphemeBreakProperty.txt, emoji-data.txt and DerivedCoreProperties.txt of one version.
"""

import pathlib
import re
import sys

# As the enum Class in graphemes.rt has them
CLASSES = ["Other", "Cr", "Lf", "Control", "Extend", "Joiner", "Regional", "Prepend", "SpacingMark", "Leading", "Vowel", "Trailing",
           "Syllable", "Pictograph", "Consonant", "Linker", "ConjunctExtend"]
BREAK = {"CR": "Cr", "LF": "Lf", "Control": "Control", "Extend": "Extend", "ZWJ": "Joiner", "Regional_Indicator": "Regional", "Prepend": "Prepend",
         "SpacingMark": "SpacingMark", "L": "Leading", "V": "Vowel", "T": "Trailing", "LV": "Syllable", "LVT": "Syllable"}


def rows(path, wanted):
    for line in path.read_text().splitlines():
        fields = [field.strip() for field in line.split("#")[0].split(";")]
        if len(fields) >= 2 and (found := wanted(fields[1:])) is not None:
            first, _, last = fields[0].partition("..")
            for code in range(int(first, 16), int(last or first, 16) + 1):
                yield code, found


def write_specs(version, runs):
    print(f"""-- Where each run of characters of one class starts, of Unicode {version}. Each ends where the next starts. Written by
-- tools/data/graphemes.py.
--
-- A run of `OpenSyllable` is one of whole Korean syllables, of which only the first and every 28th after it is open.

from Prim.Native.Nat use ℕ
from Rattle.lexicon.specs.GraphemeClass use
    Class, Consonant, ConjunctExtend, Control, Cr, Extend, Joiner, Leading, Lf, Linker, OpenSyllable, Other, Pictograph,
    Prepend, Regional, SpacingMark, Trailing, Vowel
from std.List use List, [], ◌∷◌

abbrev pub runs : List (ℕ × Class)
runs = [""")
    words = [f"({code}, {'OpenSyllable' if name == 'Syllable' else name})" for code, name in runs]
    line = "   "
    for i, word in enumerate(words):
        word += "," if i + 1 < len(words) else ""
        if len(line) + len(word) + 1 > 100:
            print(line)
            line = "   "
        line += f" {word}"
    print(line)
    print("  ]")


def main():
    is_for_specs = sys.argv[1] == "--specs"
    data = pathlib.Path(sys.argv[-1])
    version = re.search(r"-(\d+\.\d+\.\d+)", (data / "GraphemeBreakProperty.txt").read_text()).group(1)
    classes = ["Other"] * 0x110000
    for code, name in rows(data / "GraphemeBreakProperty.txt", lambda fields: BREAK[fields[0]]):
        classes[code] = name
    for code, _ in rows(data / "emoji-data.txt", lambda fields: True if fields[0] == "Extended_Pictographic" else None):
        assert classes[code] == "Other", hex(code)
        classes[code] = "Pictograph"
    for code, name in rows(data / "DerivedCoreProperties.txt", lambda fields: fields[1] if fields[0] == "InCB" else None):
        old, new = {"Consonant": ("Other", "Consonant"), "Linker": ("Extend", "Linker"), "Extend": ("Extend", "ConjunctExtend")}[name]
        # The joiner continues a conjunct too, which graphemes.rt knows.
        if classes[code] != "Joiner":
            assert classes[code] == old, (hex(code), name, classes[code])
            classes[code] = new

    starts = [code for code in range(0x110000) if code == 0 or classes[code] != classes[code - 1]]
    if is_for_specs:
        return write_specs(version, [(code, classes[code]) for code in starts])
    words = [str(code * 32 + CLASSES.index(classes[code])) for code in starts]
    print(f"//! Where each run of characters of one class starts, of Unicode {version}. Written by tools/data/graphemes.py.")
    print()
    print("/// The first code times 32, plus the class's place in `Class`. Each run ends where the next starts.")
    print(f"pub const RUNS: [u32; {len(words)}] = [")
    line = "   "
    for word in words:
        if len(line) + len(word) + 2 > 130:
            print(line)
            line = "   "
        line += f" {word},"
    print(line)
    print("];")


main()
