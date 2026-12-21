#!/usr/bin/env bash
# Compiles token and the crates below it with rustc, runs its tests against vectors/token, and lets the reference's code and PyJWT
# read what it signed.
#
#   tools/token/check.sh [debug|release] [TEST..]        TEST: vectors, properties, time
#
# debug has overflow checks on. rustc accepting this says nothing about what `rattle` does with it. TOKEN_WORK is a folder for
# what it makes. With ATPROTO=- the last two steps don't happen: they need the reference (tools/paths.sh, REFERENCE).
set -euo pipefail

mode=${1:-debug}
[ $# -eq 0 ] || shift
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
work=${TOKEN_WORK:-$DIAMONDBACK_WORK/token}
atproto=${ATPROTO:-$REFERENCE}
pin="$GENTLY ${TOKEN_CPUS:+taskset -c $TOKEN_CPUS}"
DATA_WORK=$work DATA_CRATES=${TOKEN_CRATES:-"encoding hash cbor syntax json curve token"} "$root/tools/data/build.sh" "$mode"
toolchain
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-08-15-x86_64-unknown-linux-gnu}
out=$work/build/$mode
export VECTORS=$root/vectors/token SIGNED_BY_US=$out/signed-by-us.txt
rm -f "$SIGNED_BY_US"

[ $# -gt 0 ] || set -- vectors properties
for name in "$@"; do
    $pin rustc $(cat "$out/flags") --test --crate-name "$name" -o "$out/$name" "$root/tools/token/tests/$name.rs"
    echo "== $name ($mode)"
    $pin "$out/$name" --nocapture --test-threads 4
done

if [ -e "$SIGNED_BY_US" ] && [ "$atproto" != - ]; then
    $pin node "$root/vectors/token/gen/reference.mjs" "$atproto" check < "$SIGNED_BY_US"
    $pin python3 -I "$root/vectors/token/gen/independent.py" check < "$SIGNED_BY_US"
fi
