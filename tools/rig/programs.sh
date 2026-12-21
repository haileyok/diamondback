#!/bin/bash
# Builds the server of a commit under rustc, with its own rig and the real store: once as it is, and once with `small`, the options that make checkpoints
# and accounts' files within seconds (crash/plants.py). `roomy` is as `small`, but with room for an import's batch of up to 32 MB in a file of its log and in what
# may wait for the accounts' files. With `small` the store takes no such batch, or nobody else's until it has written that one. `--movers` needs it.
# What is there already isn't built again. Prints the folder with the three programs.
#
#   tools/rig/programs.sh COMMIT        gives $PROGRAMS/COMMIT/usual, $PROGRAMS/COMMIT/small and $PROGRAMS/COMMIT/roomy
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
commit=$(git -C "$root" rev-parse --short=7 "$1^{commit}")
. "$root/tools/paths.sh"
out=${PROGRAMS:-$DIAMONDBACK_WORK/rig/up}/$commit
if [ ! -x "$out/roomy" ]; then
	rm -rf "$out"
	mkdir -p "$out/tree" "$out/tmp"
	git -C "$root" archive "$commit" | tar -x -C "$out/tree"
	cd "$out/tree"
	# Its build.py asks git which commits the crates are from.
	git init -q && git add -A && git -c core.hooksPath=/dev/null -c user.name=rig -c user.email=rig@localhost commit -q -m "$commit"
	export RIG=$out/build TMPDIR=$out/tmp
	{
		python3 -B tools/rig/build.py --real store build
		cp "$RIG/target/debug/diamondback" "$out/usual"
		python3 -B tools/rig/crash/plants.py small
		mv "$out/plants/small" "$out/small"
		sed -i 's/"segment_bytes: 4 \* MB"/"segment_bytes: 40 * MB"/; s/"tail_bytes: 2 << 20"/"tail_bytes: 40 << 20"/' tools/rig/crash/plants.py
		[ "$(grep -o '"segment_bytes: 40 \* MB"\|"tail_bytes: 40 << 20"' tools/rig/crash/plants.py | wc -l)" = 2 ]
		python3 -B tools/rig/crash/plants.py small
		mv "$out/plants/small" "$out/roomy"
	} >"$out/build.log" 2>&1 || { tail -20 "$out/build.log" >&2; exit 1; }
	# The programs are enough from here on.
	rm -rf "$out/build" "$out/plants" "$out/tree"
fi
echo "$out"
