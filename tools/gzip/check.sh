#!/usr/bin/env bash
# Compiles crates/gzip and the crates of rattle/examples/zlib that it uses with rustc, and runs its tests.
#
#   tools/gzip/check.sh [debug|release]
#
# `debug` checks overflow and bounds, which plain Rattle leaves to proofs. rustc says nothing about the contracts. SOURCE
# may be another folder with the crate's source. MORE may be more bodies, from bodies.mjs with a seed and a count.
set -euo pipefail

mode=${1:-debug}
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
work=${GZIP_WORK:-$DIAMONDBACK_WORK/gzip}
rattle=$RATTLE_REPO/rattle
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=nightly-2026-08-15-x86_64-unknown-linux-gnu
out=$work/check-$mode${VARIANT:-}
pin=$GENTLY
rm -rf "$out"
mkdir -p "$TMPDIR" "$out/written"

case $mode in
    debug) flags="-C opt-level=2 -C debug-assertions=on" ;;
    *) flags="-C opt-level=3 -C codegen-units=1" ;;
esac
# A broken variant may leave something unused.
lint=-D
[ -z "${VARIANT:-}" ] || lint=-A
flags="$flags -C target-cpu=x86-64-v3 --edition 2024 -A unused_labels -L $out"
convert="python3 $root/tools/gzip/rt2rs.py"

$pin rustc $flags -A warnings --crate-type rlib --crate-name rattle_std -o "$out/librattle_std.rlib" "$root/tools/gzip/rattle_std.rs"
externs="--extern rattle_std=$out/librattle_std.rlib"
for crate in bytes common inflate checksum; do
    folder=$rattle/examples/zlib/$crate/src
    [ -e "$folder" ] || folder=$rattle/third_party/adler2/checksum/src
    $convert "$folder" "$out/src/$crate"
    $pin rustc $flags -A warnings --crate-type rlib --crate-name "$crate" -o "$out/lib$crate.rlib" $externs "$out/src/$crate/lib.rs"
    externs="$externs --extern $crate=$out/lib$crate.rlib"
done
$convert "${SOURCE:-$root/crates/gzip/src}" "$out/src/gzip"
# Without the tests first, for warnings about what nothing uses.
sed -i 's/, dead_code)\]/)]/' "$out/src/gzip/lib.rs"
sed -i "s/pub(crate) far: &'a/#[expect(dead_code)] &/" "$out/src/gzip/spelling.rs" # only contracts read it
$pin rustc $flags $lint warnings --crate-type rlib --crate-name gzip -o "$out/libgzip.rlib" $externs "$out/src/gzip/lib.rs"
cp "$root/tools/gzip/inside.rs" "$out/src/gzip/"
echo '#[cfg(test)] mod inside;' >> "$out/src/gzip/lib.rs"
$pin rustc $flags --test -o "$out/tests" $externs "$out/src/gzip/lib.rs"
VECTORS=$root/vectors/gzip WRITTEN=$out/written $pin "$out/tests" --nocapture --test-threads 1
$pin python3 -I "$root/tools/gzip/written.py" "$out/written"
$pin node "$root/tools/gzip/written.mjs" "$out/written"
# Built from vectors/gzip/generate/streams.go, as it says there.
if [ -x "$work/out/gostreams" ]; then $pin "$work/out/gostreams" read "$out/written"; fi
