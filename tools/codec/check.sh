#!/usr/bin/env bash
# Compiles encoding, hash, cbor and car with rustc, and runs their tests against vectors/codec.
#
#   tools/codec/check.sh [debug|release|bench]
#
# `debug` checks overflow and bounds, which plain Rattle leaves to proofs. rustc says nothing about the contracts.
set -euo pipefail

mode=${1:-debug}
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
work=${CODEC_WORK:-$DIAMONDBACK_WORK/codec}
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=nightly-2026-08-15-x86_64-unknown-linux-gnu
out=$work/rustc-$mode
pin=$GENTLY
mkdir -p "$TMPDIR" "$out"

case $mode in
    debug) flags="-C opt-level=1 -C debug-assertions=on" ;;
    *) flags="-C opt-level=3 -C codegen-units=1" ;;
esac
flags="$flags --edition 2024 -A unused_labels -D warnings -L $out"

externs=""
for crate in encoding hash cbor car; do
    source=$root/crates/$crate/src
    rm -rf "$out/src/$crate"
    python3 "$root/tools/strip.py" "$source" "$out/src/$crate"
    $pin rustc $flags --crate-type rlib --crate-name "$crate" -o "$out/lib$crate.rlib" $externs "$out/src/$crate/lib.rs"
    externs="$externs --extern $crate=$out/lib$crate.rlib"
done

if [ "$mode" = bench ]; then
    $pin rustc $flags -o "$out/bench" $externs "$root/tools/codec/bench.rs"
    exec $pin "$out/bench" "$root/vectors/codec"
fi
$pin rustc $flags -A dead_code --test -o "$out/vectors" $externs "$root/tools/codec/vectors.rs"
VECTORS=$root/vectors/codec $pin "$out/vectors" --nocapture --test-threads 1
