#!/usr/bin/env python3
"""Breaks crates/gzip in one place at a time, and shows that the tests notice each time.

    mutants.py [WORD]     only those whose names have the word
"""

import os
import pathlib
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORK = pathlib.Path(os.environ.get("GZIP_WORK", paths.WORK / "gzip"))

# A name, the file, what stands there, and what comes instead.
MUTANTS = [
    ("gzip's second byte isn't checked", "frame.rt", "bytes[0] != 0x1f || bytes[1] != 0x8b", "bytes[0] != 0x1f"),
    ("gzip's method isn't checked", "frame.rt", "if bytes[2] != 8 {", "if false {"),
    ("a reserved flag is taken", "frame.rt", "if flags >= 32 {", "if flags >= 64 {"),
    ("the extra field isn't skipped", "frame.rt", "at += 2 + load16(bytes, at) as usize;", "at += 2;"),
    ("the comment isn't skipped", "frame.rt", "if flags / 16 % 2 == 1 {", "if false {"),
    ("the header's CRC isn't checked", "frame.rt", "if load16(bytes, at) as u32 != crc % 65536 {", "if false {"),
    ("the CRC isn't checked", "frame.rt", "if load32(bytes, at) != !crc32::update(crc32::START, content) {", "if false {"),
    ("the length isn't checked", "frame.rt", "if load32(bytes, at + 4) as usize != content.len() % 0x1_0000_0000 {", "if false {"),
    ("zlib's header check is skipped", "frame.rt", "if (cmf as u32 * 256 + flg as u32) % 31 != 0 {", "if false {"),
    ("zlib's method isn't checked", "frame.rt", "if cmf % 16 != 8 {", "if false {"),
    ("a window of 64 KB is taken", "frame.rt", "if cmf / 16 > 7 {", "if cmf / 16 > 8 {"),
    ("a dictionary is ignored", "frame.rt", "if flg / 32 % 2 == 1 {", "if false {"),
    ("the Adler-32 isn't checked", "frame.rt", "if load32(bytes, at).swap_bytes() != checksum::adler32(content) {", "if false {"),
    ("only the first member is read", "bodies.rt", "if at == bytes.len() || bytes[at] == 0 {", "if true {"),
    ("garbage after a member is ignored", "bodies.rt", "bytes[at] == 0 {", "bytes[at] != 0x1f {"),
    ("zeros after a member are refused", "bodies.rt", "|| bytes[at] == 0 {", "{"),
    ("any number of members", "bodies.rt", "        left -= 1;\n", ""),
    ("the limit is exact while decoding", "bodies.rt", "(limit.min(usize::MAX / 2) / PART + 1) * PART", "limit.min(usize::MAX / 2) + 1"),
    ("the limit is that of the room", "bodies.rt", "Ok(len) if len <= limit =>", "Ok(len) if len <= room =>"),
    ("a cut body is never too large", "bodies.rt", "Err(Cut(len)) if len <= limit =>", "Err(Cut(_)) =>"),
    ("content before a cut trailer isn't counted", "bodies.rt", "Err(Cut(_)) => Err(Cut(len)),\n                        Err(problem)", "Err(Cut(_)) => Err(Cut(0)),\n                        Err(problem)"),
    ("content before a cut member isn't counted", "bodies.rt", "return Err(Cut(end + len))", "return Err(Cut(len))"),
    ("the length in the trailer is believed", "bodies.rt", "matches!(result, Err(TooLarge)) && first < room", "false"),
    ("a bomb gets the room that it asks for", "bodies.rt", ".saturating_add(common::SLACK).min(room);", ".saturating_add(common::SLACK);"),
    ("raw streams have a header", "bodies.rt", "Format::Raw => raw(bytes, out),", "Format::Raw => zlib(bytes, out),"),
    ("why: any kind of block", "why.rt", '_ => Err(Damaged("invalid block type")),', "_ => reader.stored(),"),
    ("why: a stored length isn't compared", "why.rt", "if self.number(16)? != 65535 - len {", "if self.number(16)? > 65535 {"),
    ("why: 287 literals", "why.rt", "if near > 286 || far > 30 {", "if far > 30 {"),
    ("why: 31 distances", "why.rt", "if near > 286 || far > 30 {", "if near > 286 {"),
    ("why: a code for lengths that isn't whole", "why.rt", "if !is_empty && !matches!(fill, Fill::Whole) {", "if false {"),
    ("why: an empty code for lengths is wrong", "why.rt", "if !is_empty && !matches!(fill, Fill::Whole) {", "if !matches!(fill, Fill::Whole) {"),
    ("why: a repeat of nothing", "why.rt", "                if n == 0 {\n", "                if false {\n"),
    ("why: a repeat past the end", "why.rt", "if times > near + far - n {", "if times > near + far + 1 - n {"),
    ("why: no end of block", "why.rt", "if lengths[256] == 0 {", "if false {"),
    ("why: literals that aren't whole", "why.rt", "matches!(fill, Fill::Partly) && literals.is_small()", "matches!(fill, Fill::Partly)"),
    ("why: distances that aren't whole", "why.rt", "matches!(fill, Fill::Partly) && distances.is_small()", "matches!(fill, Fill::Partly)"),
    ("why: small codes are wrong", "why.rt", "matches!(fill, Fill::Partly) && distances.is_small()", "false"),
    ("why: symbol 286", "why.rt", "Some(symbol) if symbol < 286 =>", "Some(symbol) if symbol < 287 =>"),
    ("why: distance symbol 30", "why.rt", "Some(far) if far < 30 =>", "Some(far) if far < 31 =>"),
    ("why: distances aren't checked", "why.rt", "distance > self.made {", "distance > 40_000 {"),
    ("why: distances are checked before the room", "why.rt", "self.made < self.room && distance", "distance"),
    ("why: the output has no end", "why.rt", "if self.room - self.made < len {", "if false {"),
    ("CRC: a place is wrong", "crc32.rt", "load(out, at - 183)", "load(out, at - 182)"),
    ("CRC: old bytes stay behind the last part", "crc32.rt", "    out[FAR..2 * FAR + 32].fill(0);\n", ""),
    ("CRC: the register is lost", "crc32.rt", "    *chunk_at_mut(&mut out, 0) = register.to_le_bytes();\n", ""),
    ("CRC: a table is wrong", "crc32.rt", "tables[0][(value % 256) as usize]", "tables[0][(value % 128) as usize]"),
    ("the table is believed for 4 bytes", "search.rt", "let len = match16(data, at, from);", "let len = match16(data, at, from).max(4);"),
    ("the table is believed for 16 bytes", "search.rt", "let len = match16(data, at, from);", "let len = 16;"),
    ("a place before the start is taken", "search.rt", "distance < REACH && place.wrapping_sub(distance) < place", "distance < REACH && distance > 0"),
    ("matches of 259 bytes", "search.rt", "const LONGEST: usize = 258;", "const LONGEST: usize = 259;"),
    ("matches farther than 32768", "search.rt", "pub(crate) const REACH: usize = 32768;", "pub(crate) const REACH: usize = 33000;"),
    ("the search reads past the end", "search.rt", "const TAIL: usize = 17;", "const TAIL: usize = 8;"),
    ("no room is made for tokens", "search.rt", "blocks.reserve(at, STRETCH + 9);", "blocks.reserve(at, 9);"),
    ("answers' places overlap", "lib.rt", "            .wrapping_add(REACH as u32);", "            .wrapping_sub(bytes.len() as u32);"),
    ("more tokens than there are", "blocks.rt", "&tokens[..count],", "&tokens[..(count + 1).min(tokens.len())],"),
    ("a part ends inside a byte", "blocks.rt", "write_stored(input, input.len(), input.len(), false, &mut sink);", "sink.align();"),
    ("the last block isn't marked", "block.rt", "sink.put(last as u64 + 4, 3);", "sink.put(4, 3);"),
    ("the ready code's last block isn't marked", "ready.rt", "sink.put(last as u64 + 4, 3);", "sink.put(4, 3);"),
    ("a block that was given up stays", "block.rt", "            return;\n        }\n        sink.rewind(place);\n    }\n    let counts", "            return;\n        }\n    }\n    let counts"),
    ("the ready code is used for all", "block.rt", "&& (sink.len() - before) / 7 <= len {", "{"),
    ("stored blocks of 65536 bytes", "block.rt", "const MOST_STORED: usize = 65535;", "const MOST_STORED: usize = 65536;"),
    ("too many bits for a word", "sink.rt", "if n + k > MOST_BITS {", "if n + k > 64 {"),
    ("the whole buffer goes out", "sink.rt", "        self.out.extend_from_slice(&self.buffer[..self.cursor.at]);\n    }\n}", "        self.out.extend_from_slice(&self.buffer[..self.cursor.at + 1]);\n    }\n}"),
    ("rewind forgets where the stream starts", "sink.rt", "self.out.truncate(self.start + place.at);", "self.out.truncate(place.at);"),
    ("no code for the end is counted", "tokens.rt", "    counts[END] = 1;\n", ""),
    ("second literals aren't counted", "tokens.rt", "lows[byte].wrapping_add(highs[256 + byte])", "lows[byte]"),
    ("the CRC starts anew in each part", "lib.rt", "stream.register = crc32::update(stream.register, bytes);", "stream.register = crc32::update(crc32::START, bytes);"),
    ("the length is that of the last part", "lib.rt", "stream.len = stream.len.wrapping_add((bytes.len() % 0x1_0000_0000) as u32);", "stream.len = bytes.len() as u32;"),
    ("each part has a header", "lib.rt", "            stream.has_begun = true;\n", ""),
]


def main():
    word = sys.argv[1] if len(sys.argv) > 1 else ""
    missed = []
    chosen = [mutant for mutant in MUTANTS if word in mutant[0]]
    for name, file, old, _ in MUTANTS:
        assert old in (ROOT / "crates/gzip/src" / file).read_text(), f"{name}: not in {file}"
    for name, file, old, new in chosen:
        source = WORK / "mutant"
        shutil.rmtree(source, ignore_errors=True)
        shutil.copytree(ROOT / "crates/gzip/src", source)
        text = (source / file).read_text()
        (source / file).write_text(text.replace(old, new, 1))
        run = subprocess.run([ROOT / "tools/gzip/check.sh", "debug"], env={**os.environ, "SOURCE": str(source), "VARIANT": "-mutant"}, capture_output=True, text=True)
        text = run.stdout + run.stderr
        by = sorted(set(re.findall(r"^    inside::(\w+)", text, re.M)))
        if not by and "test result: ok" in text and run.returncode:
            by = ["another decoder"]
        built = "running" in text
        print(f"{'caught ' if by else 'MISSED ' if built else 'NO BUILD'} {name}: {', '.join(by) if by else text[-600:] if run.returncode else ''}", flush=True)
        if not by:
            missed.append(name)
    print(f"{len(chosen) - len(missed)} of {len(chosen)} caught")
    sys.exit(bool(missed))


main()
