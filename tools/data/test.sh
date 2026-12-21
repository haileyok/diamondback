#!/usr/bin/env bash
# Builds the crates with rustc (tools/data/build.sh) and runs the tests in vectors/data/tests.
#
#   tools/data/test.sh [debug|release] [TEST..]
set -euo pipefail

mode=${1:-debug}
[ $# -eq 0 ] || shift
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
# A folder for each checkout, or two that build at once test each other's code.
work=${DATA_WORK:-$DIAMONDBACK_WORK/$(basename "$root")}
"$root/tools/data/build.sh" "$mode"
toolchain
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-08-15-x86_64-unknown-linux-gnu}
out=$work/build/$mode
export VECTORS=$root/vectors/data
[ $# -gt 0 ] || set -- $(cd "$root/vectors/data/tests" && ls *.rs | sed 's/\.rs$//')
for name in "$@"; do
    gently rustc $(cat "$out/flags") --test --crate-name "$name" -o "$out/$name" "$root/vectors/data/tests/$name.rs"
    echo "== $name ($mode)"
    gently "$out/$name" --nocapture --test-threads 8
done
