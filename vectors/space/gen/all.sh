#!/usr/bin/env bash
# Writes all of ../*.txt again: all.sh ATPROTO [NAME..]
set -euo pipefail
cd "$(dirname "$0")"
atproto=$(realpath "$1")
shift
[ $# -gt 0 ] || set -- $(ls *.mjs | sed 's/\.mjs$//' | grep -v '^common$')
for name in "$@"; do
    node "$name.mjs" "$atproto" > "../$name.new" || { rm -f "../$name.new"; echo "FAILED $name" >&2; exit 1; }
    mv "../$name.new" "../$name.txt"
    echo "$name: $(grep -c . "../$name.txt") lines"
done
