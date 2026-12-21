#!/bin/bash
# Makes commits.txt and events.txt again: make.sh FOLDER. In FOLDER/node_modules is the reference: npm install @atproto/repo@0.12.2 @atproto/crypto
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../tools/paths.sh"
folder=$(cd "$1" && pwd)
work=${TREE_SPECS_WORK:-$DIAMONDBACK_WORK/tree-specs}
mkdir -p "$work/tmp"
export TMPDIR="$work/tmp" GOTOOLCHAIN=local GOPROXY=off
gently node "$here/commits.mjs" "$folder" < "$here/../tree/sequences.jsonl" > "$here/commits.txt"
(cd "$here/../tree" && gently go build -o "$work/events" ../tree-specs/events.go)
gently python3 "$here/../../tools/tree-specs/events.py" "$work/events" > "$here/events.txt"
