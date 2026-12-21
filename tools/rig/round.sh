#!/bin/bash
# Everything on this commit. It runs the tests of all crates, builds the server and compares it with the reference on the scenarios of M1 and M2: as it is, with a
# store that is often cold, and on the real store. Then it writes conformance/RESULTS.md. If a check fails, nothing else happens.
#
#   tools/rig/round.sh NAME [EARLIER RUN...] [M2 EARLIER RUN...]    the earlier runs come first in RESULTS.md. This one is NAME for M1 and NAME-m2 for M2
#   OLD=COMMIT tools/rig/round.sh ..                                at the end, also whether this server takes over what the one of that commit has left
set -uo pipefail
cd "$(dirname "$0")/../.." || exit
. tools/paths.sh
name=${1:?NAME of the run}
shift
[ -z "$(git status --short)" ] || { git status --short; echo "commit that first"; exit 1; }
rig=$DIAMONDBACK_WORK/rig
runs=${RIG_CONF:-$rig/conf}/runs
mkdir -p "$runs"
for run in "$@"; do
	[ "$run" = M2 ] || [ -f "$runs/$run/report.json" ] || { echo "there is no $runs/$run/report.json, and the table at the end needs it"; exit 1; }
done
tools/rig/check-all.sh || exit
tools/rig/build.py build >"$runs/build.log" 2>&1 || { grep -v "this checkout" "$runs/build.log" | tail -40; exit 1; }
RIG=$rig/build-real tools/rig/build.py --real store build >>"$runs/build.log" 2>&1 || { tail -40 "$runs/build.log"; exit 1; }
grep "STAND-IN\|mismatch" "$runs/build.log"
logs=()
for milestone in M1 M2; do
	run=$name
	[ $milestone = M1 ] || run=$name-m2
	tools/rig/conform.py run "$run" $milestone >"$runs/$run.txt" 2>&1 || { tail -5 "$runs/$run.txt"; exit 1; }
	tools/rig/conform.py run "$run-cold" --store cold=0.2,conflict=0.05 --against "$run" $milestone >"$runs/$run-cold.txt" 2>&1
	tail -4 "$runs/$run-cold.txt" | cut -c1-300
	RIG=$rig/build-real tools/rig/conform.py run "$run-real" --against "$run" $milestone >"$runs/$run-real.txt" 2>&1
	tail -4 "$runs/$run-real.txt" | cut -c1-300
	logs+=("$runs/$run/server.log" "$runs/$run-cold/server.log" "$runs/$run-real/server.log")
done
earlier=" $* "
first=${earlier%% M2 *} second=
[ "$first" = "$earlier" ] || second=${earlier#* M2 }
# shellcheck disable=SC2086
tools/rig/conform.py table $first "$name" M2 $second "$name-m2" | cut -c1-300 | sed '/^## Pass/,$d'
if [ -n "${OLD:-}" ]; then
	old=$(tools/rig/programs.sh "$OLD") new=$(tools/rig/programs.sh HEAD) || exit
	for kind in "usual" "small --keeps-events 60"; do
		set -- $kind
		gently tools/rig/upgrade.py "$old/$1" "$new/$1" "${@:2}" >"$runs/$name-upgrade-$1.txt" 2>&1
		echo "the data of $OLD under this one, $1: exit $?, $(tail -1 "$runs/$name-upgrade-$1.txt")"
	done
fi
echo "what our server logged:"
cat "${logs[@]}" | grep -v "^egress\|^slot\|TEST STORE\|^rig:" | sort | uniq -c | sort -rn | head
