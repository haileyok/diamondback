#!/usr/bin/env bash
# CPU time of what syntax, json, lexicon and cbor do for one request, beside the reference's own functions.
#
#   tools/data/bench/run.sh [ours|theirs|both] [CPU] [ROUNDS]
#
# Ours is compiled by rustc in release mode, and NOT by rattle: a number here says what the design costs, not what the server will
# take. Each side runs on one thread of one CPU. Other programs may run beside it, so each step is timed 41 times in a round, the sides take
# turns, and the table has the median of all rounds and the quartiles that are farthest apart. BEFORE names another build of ours.rs,
# such as an older commit's, which takes its turn too and stands in the table in place of the reference.
set -euo pipefail

which=${1:-both}
cpu=${2:-3}
rounds=${3:-3}
root=$(cd "$(dirname "$0")/../../.." && pwd)
. "$root/tools/paths.sh"
# A folder for each checkout, or two that build at once test each other's code.
work=${DATA_WORK:-$DIAMONDBACK_WORK/$(basename "$root")}
here=$root/tools/data/bench
pin="$GENTLY taskset -c $cpu"
mkdir -p "$work/bench"
[ -e "$work/bench/inputs/queries.tsv" ] || $pin node "$here/inputs.mjs" "$REFERENCE" "$work/bench/inputs"
if [ "$which" != theirs ]; then
    "$root/tools/data/build.sh" release
    toolchain
    export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-nightly-2026-08-15-x86_64-unknown-linux-gnu}
    gently rustc $(cat "$work/build/release/flags") -o "$work/bench/ours" "$here/ours.rs"
fi
[ "$which" = theirs ] || : > "$work/bench/ours.tsv"
[ "$which" = ours ] || : > "$work/bench/theirs.tsv"
[ -z "${BEFORE:-}" ] || : > "$work/bench/before.tsv"
for _ in $(seq "$rounds"); do
    [ "$which" = theirs ] || $pin "$work/bench/ours" "$work/bench/inputs" >> "$work/bench/ours.tsv"
    [ "$which" = ours ] || $pin node "$here/theirs.mjs" "$REFERENCE" "$work/bench/inputs" >> "$work/bench/theirs.tsv"
    [ -z "${BEFORE:-}" ] || $pin "$BEFORE" "$work/bench/inputs" >> "$work/bench/before.tsv"
done
other=$work/bench/${BEFORE:+before}
[ -n "${BEFORE:-}" ] || other=$work/bench/theirs
python3 "$here/table.py" "$work/bench/ours.tsv" "$other.tsv"
