#!/usr/bin/env bash
# Compiles space and the crates below it with rustc, and runs its tests against vectors/space, which the reference's code made.
#
#   tools/space/check.sh [debug|release] [TEST..]        TEST: vectors, properties
#   tools/space/check.sh bench                           how long the parts take, beside the reference's library
#
# debug has overflow checks on. rustc accepting this says nothing about what `rattle` does with it. SPACE_WORK is a folder for what it makes.
set -euo pipefail

mode=${1:-debug}
[ $# -eq 0 ] || shift
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
work=${SPACE_WORK:-$DIAMONDBACK_WORK/space}
build=$mode
[ "$mode" != bench ] || build=release
DATA_WORK=$work DATA_CRATES=${SPACE_CRATES:-"encoding hash cbor syntax json curve token space"} "$root/tools/data/build.sh" "$build"
toolchain
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-08-15-x86_64-unknown-linux-gnu}
out=$work/build/$build
export VECTORS=$root/vectors/space

if [ "$mode" = bench ]; then
    gently rustc $(cat "$out/flags") -C target-cpu=x86-64-v3 --crate-name bench -o "$out/bench" "$root/tools/space/bench.rs"
    echo "== rustc"
    gently "$out/bench"
    if [ -x "$COMPILER" ]; then
        # A tree of its own, since compile.py takes the crates beside it.
        rm -rf "$out/tree"
        mkdir -p "$out/tree/crates/bench/src" "$out/tree/tools"
        cp -r "$root"/crates/{encoding,hash,cbor,syntax,json,curve,token,space} "$out/tree/crates/"
        cp -r "$root"/tools/{rattle,clauses} "$root"/tools/*.py "$out/tree/tools/"
        sed '0,/^use /s//#![dialect(Rust)]\n\nuse /' "$root/tools/space/bench.rs" > "$out/tree/crates/bench/src/main.rt"
        sed -e 's/rattle_library/rattle_binary/; s/name = "space"/name = "bench"/; /visibility/d; s|"//crates/token",|"//crates/space",|' "$root/crates/space/BUILD.bazel" > "$out/tree/crates/bench/BUILD.bazel"
        python3 "$out/tree/tools/rattle/compile.py" "$COMPILER" --out "$out/compiled" --checked --optimize 3 --link --jobs 4 bench > "$out/compiled.log" || { cat "$out/compiled.log"; exit 1; }
        echo "== Rattle's compiler, with --checked"
        gently "$out/compiled/checked/bench.link"
    fi
    if [ -d "$REFERENCE" ]; then
        echo "== the reference's library, in node $(node --version)"
        gently node "$root/tools/space/bench.mjs" "$REFERENCE"
    fi
    exit
fi

[ $# -gt 0 ] || set -- vectors properties
for name in "$@"; do
    gently rustc $(cat "$out/flags") --test --crate-name "$name" -o "$out/$name" "$root/tools/space/tests/$name.rs"
    echo "== $name ($mode)"
    gently "$root/tools/limited" -t 300 "$out/$name" --nocapture --test-threads 4
done
