#!/bin/bash
# Writes sequences for the seeds FROM to TO, with COUNT repositories each, to FOLDER, runs them with tools/tree/run.sh, and has
# atmos and indigo check the events: all.sh FROM TO COUNT FOLDER. The reference is in FOLDER/ref, where one installs it once:
# npm install --prefix FOLDER/ref @atproto/repo@0.12.2 @atproto/crypto
set -eu
from=$1 to=$2 count=$3 folder=$4
cd "$(dirname "$0")"
. ../../tools/paths.sh
mkdir -p "$folder/sequences" "$folder/events" "$folder/tmp"
rm -f "$folder"/sequences/*.jsonl "$folder"/events/*.events
export TMPDIR="$folder/tmp" GOTOOLCHAIN=local
gently go build -o "$folder/gen" ./gen
gently go build -o "$folder/check" ./check
for seed in $(seq "$from" "$to"); do
    [ $(jobs -p | wc -l) -lt 4 ] || wait -n 2>/dev/null || wait
    (gently "$folder/gen" "$seed" "$count" | gently node ref.mjs "$folder/ref" > "$folder/sequences/$seed.jsonl") &
done
wait
TREE_EVENTS="$folder/events" TREE_SEQUENCES=$(echo "$folder"/sequences/*.jsonl) \
    ../../tools/tree/run.sh test -p tests --test sequences -- --nocapture | grep -v '^$'
gently "$folder/check" "$folder"/events/*.events
