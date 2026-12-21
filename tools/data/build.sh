#!/usr/bin/env bash
# Compiles syntax, json and lexicon with rustc, and the crates that they use.
#
#   tools/data/build.sh [debug|release]
#
# debug has overflow and bounds checks on, so a goal that a run would break shows as a panic. Rattle itself never sees this.
set -euo pipefail

mode=${1:-debug}
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
# A folder for each checkout, or two that build at once test each other's code.
work=${DATA_WORK:-$DIAMONDBACK_WORK/$(basename "$root")}
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-08-15-x86_64-unknown-linux-gnu}
out=$work/build/$mode
mkdir -p "$TMPDIR" "$out"
flags="--edition 2024 -A dead_code -A unused_imports -A unused_labels -L $out"
case $mode in
    debug) flags="$flags -C opt-level=1 -C overflow-checks=on -C debug-assertions=on" ;;
    release) flags="$flags -C opt-level=3 -C codegen-units=1" ;;
esac

externs=""
for crate in ${DATA_CRATES:-encoding hash cbor syntax json lexicon}; do
    # DATA_BUILT names those that are in $out already.
    case " ${DATA_BUILT:-} " in *" $crate "*) externs="$externs --extern $crate=$out/lib$crate.rlib"; continue ;; esac
    rm -rf "$out/src/$crate"
    python3 "$root/tools/strip.py" "$root/crates/$crate/src" "$out/src/$crate"
    gently rustc $flags --crate-type rlib --crate-name "$crate" -o "$out/lib$crate.rlib" $externs "$out/src/$crate/lib.rs"
    externs="$externs --extern $crate=$out/lib$crate.rlib"
done
echo "$flags$externs" > "$out/flags"
