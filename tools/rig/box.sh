#!/bin/bash
# box.sh NAME BINARY SCRIPT ARGUMENTS...: runs one of tools/rig's scripts on a program that Rattle's compiler made, in a box: no network but a loopback of
# its own, everything else read-only, one folder to write, and 8 GB of memory for all of it.
#
#   tools/rig/box.sh first ../programs/PROGRAM crash.py --seed 901 --rounds 25
#
# upgrade.py wants two programs. BINARY is the newer one then, and OLD names the older one: OLD=.../usual tools/rig/box.sh NAME BINARY upgrade.py ..
#
# What it writes is in $BOXES/NAME (default rig/boxes in $DIAMONDBACK_WORK, see tools/paths.sh), and what it says in $BOXES/NAME.log.
# `ends.py full` makes a box of its own, with Docker, and needs none of this.
set -u
rig=$(cd "$(dirname "$0")" && pwd)
tools=$(dirname "$rig")
. "$tools/paths.sh"
boxes=${BOXES:-$DIAMONDBACK_WORK/rig/boxes}
name=$1 binary=$(realpath "$2") script=$3
shift 3
programs=(--binary "$binary") old=$(realpath "${OLD:-$binary}")
box=$boxes/$name
rm -rf "$box"
mkdir -p "$box/tmp" "$box/go"
{
	[ "$script" != upgrade.py ] || { programs=("$old" "$binary") && echo "from $old, sha256 $(sha256sum "$old" | cut -c1-12)"; }
	echo "$script $* on $(basename "$binary"), sha256 $(sha256sum "$binary" | cut -c1-12), $(date -u +%H:%M) UTC"
	systemd-run --user --scope --quiet -p MemoryMax=8G -p MemorySwapMax=0 \
		$GENTLY bwrap --unshare-all --die-with-parent --new-session --clearenv \
		--setenv PATH "$HOME/.nix-profile/bin:/usr/local/go/bin:/usr/bin" --setenv HOME "$HOME" --setenv TMPDIR "$box/tmp" --setenv RIG "$box" --setenv GOCACHE "$box/go" \
		--setenv PYTHONDONTWRITEBYTECODE 1 --ro-bind /usr /usr --ro-bind-try /nix /nix --ro-bind /etc /etc --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
		--symlink usr/bin /bin --ro-bind-try "$HOME/.nix-profile" "$HOME/.nix-profile" --ro-bind-try "$HOME/go/pkg/mod" "$HOME/go/pkg/mod" \
		--ro-bind "$rig" "$rig" --ro-bind "$tools/paths.py" "$tools/paths.py" --ro-bind "$binary" "$binary" --ro-bind "$old" "$old" --dev /dev --proc /proc --tmpfs /tmp --bind "$box" "$box" \
		"$rig/$script" "${programs[@]}" "$@"
	status=$?
	echo "exit $status"
} >"$boxes/$name.log" 2>&1
exit "$status"
