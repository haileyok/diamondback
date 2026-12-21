#!/usr/bin/env python3
"""Writes crates/gzip, and the crates of Rattle that it uses, as packages for cargo and rustc.

    tools/gzip/crates.py OUT [SOURCE]      into OUT/gzip, OUT/bytes and so on. SOURCE: default crates/gzip/src of this checkout

Prints the names. rt2rs.py, beside this, says what it changes, and check.sh runs the crate's own tests.
"""

import importlib.util
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import paths  # noqa: E402

RATTLE = paths.RATTLE_REPO / "rattle"
ZLIB = RATTLE / "examples/zlib"
START = "#![feature(portable_simd)]\n#![allow(warnings)]\n"


def to_rust():
    """rt2rs.py's. `python3 -I` doesn't look for modules beside a script."""
    spec = importlib.util.spec_from_file_location("rt2rs", HERE / "rt2rs.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.to_rust


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists() or path.read_text() != text:  # an untouched file isn't compiled again
        path.write_text(text)


def main():
    out = pathlib.Path(sys.argv[1])
    own = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else HERE.parent.parent / "crates/gzip/src"
    sources = {name: ZLIB / name / "src" for name in ("bytes", "common", "inflate")}
    sources |= {"checksum": RATTLE / "third_party/adler2/checksum/src", "gzip": own}
    convert, uses = to_rust(), {"rattle_std": []}
    write(out / "rattle_std/src/lib.rs", (HERE / "rattle_std.rs").read_text())
    for name, folder in sources.items():
        texts = {path.relative_to(folder): convert(path.read_text()) for path in sorted(folder.rglob("*.rt"))}
        for path, text in texts.items():
            write(out / name / "src" / path.with_suffix(".rs"), START + text if path.name == "lib.rt" else text)
        code = "\n".join(texts.values())
        uses[name] = [other for other in uses if re.search(rf"\b{other}::", code)]
    for name, others in uses.items():
        depends = "".join(f'{other} = {{ path = "../{other}" }}\n' for other in others)
        write(out / name / "Cargo.toml", f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\n{depends}')
    print(*uses)


main()
