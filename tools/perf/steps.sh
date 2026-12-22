#!/usr/bin/env bash
# Counts the instructions that a build of ours runs for each kind of request, function by function. steps.py reads what it leaves in OUT.
#
#   steps.sh OUT PROGRAM KINDS [DIVIDE]      KINDS as for -only, separated by semicolons. DIVIDE: so many times fewer requests than usually, 100 if it isn't given
#
# A machine's load doesn't matter to it, so it finds a difference of one per cent that no clock would show. It takes some microseconds for each instruction: a getRecord has 50,000 of
# them, an upload of 1 MB 40 million and a password 300 million, so leave those two out. The variables are those of several.sh.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
. "$root/tools/paths.sh"
[[ $# -ge 3 ]] || { sed -n '2,8p' "$0"; exit 2; }
out=$1 program=$2 kinds=$3
export SCRATCH=${SCRATCH:-$DIAMONDBACK_WORK/crypto/steps} CONF_NAME=${CONF_NAME:-crypto-steps} CONF_PORT=${CONF_PORT:-28524} CORE=${CORE:-5}
state=$SCRATCH/conf/home/state/$CONF_NAME
docker rm -f "cocoon-conf-$CONF_NAME" >/dev/null 2>&1 || true
rm -rf "$out" "$state/steps"
mkdir -p "$out" "$state/bin" "$state/steps"
gcc -O2 -Wall -Wextra -static -o "$state/bin/steps" "$here/sampler/steps.c"
cp "$program" "$state/bin/stepped"
nm -S --defined-only "$program" | grep -i ' t ' >"$out/names"
cp "$out/names" "$state/steps/"
printf '#!/bin/sh\nCORE_OF=%s exec /state/bin/steps /state/steps/names /state/steps/out /state/bin/stepped\n' "$CORE" >"$state/bin/stepping.sh"
chmod +x "$state/bin/stepping.sh"
RUNS=$program "$here/several.sh" "$out/raw.json" "${NAME:-ours}=$state/bin/stepping.sh" -- -steps /state/steps/out -rounds 1 -warm 0 -divide "${4:-100}" -only "$kinds"
rm -f "$state/steps/out.pid"
cp "$state/steps/"out.* "$out/"
