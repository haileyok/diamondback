#!/usr/bin/env bash
# Compiles this checkout's crates with rustc, less what only Rattle has (tools/strip.py says what), and runs the tests in
# tools/surface/tests.
#
#   check.sh [ARGUMENTS OF cargo]      default: test -p tests -p diamondback -p server
#
# This says whether the code is right as Rust, and nothing about the rattle compiler. Everything it makes is in $SCRATCH.
# http and store come from standins/, since these tests look at what a handler put into the store, and call the driver without
# a socket. tools/rig/build.py takes the real http.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
SCRATCH=${SCRATCH:-$DIAMONDBACK_WORK/surface/check}
export RUSTUP_TOOLCHAIN=nightly-2026-08-15 RUSTFLAGS=${RUSTFLAGS--Awarnings}
[[ $# -gt 0 ]] || set -- test -p tests -p diamondback -p server
standins=${STANDINS-http store}

# Two at once in the same place would test each other's code. The lock ends with the last program that this starts.
mkdir -p "$SCRATCH"
exec 9>"$SCRATCH/lock"
flock -n 9 || { echo "$SCRATCH is in use: this waits for it. With another SCRATCH it needn't." >&2; flock 9; }

# gzip uses crates of Rattle's, and brings them with their manifests.
gzip=$(python3 -I "$root/tools/gzip/crates.py" "$SCRATCH/crates")
crates=()
for folder in "$root"/crates/*/; do
	crate=$(basename "$folder")
	out=$SCRATCH/crates/$crate
	[[ $crate != gzip ]] || continue
	if [[ " $standins " == *" $crate "* ]]; then
		folder=$here/standins/$crate
		echo "$crate: stand-in"
	fi
	# It copies the files of the real store.
	[[ $crate != backup || " $standins " != *" store "* ]] || folder=$root/tools/rig/backup
	python3 -I "$root/tools/strip.py" "$folder/src" "$out/src"
	[[ $crate != diamondback || " $standins " != *" store "* ]] || cp "$root/tools/rig/backup/backups.rs" "$out/src/"
	crates+=("$crate")
done
# What earlier checkouts had
for folder in "$SCRATCH"/crates/*/; do
	[[ " ${crates[*]} $gzip " == *" $(basename "$folder") "* ]] || rm -r "$folder"
done
rm -f "$SCRATCH/tests"
ln -s "$here/tests" "$SCRATCH/tests"

# A crate may use any crate that it names.
for crate in "${crates[@]}"; do
	manifest=$SCRATCH/crates/$crate/Cargo.toml
	{
		printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\nlinux_shim = { path = "%s/tools/rig/linux_shim" }\n' "$crate" "$root"
		for other in "${crates[@]}" gzip; do
			if [[ $other != "$crate" ]] && grep -rqE "\b$other::|\buse $other\b" "$SCRATCH/crates/$crate/src"; then
				printf '%s = { path = "../%s" }\n' "$other" "$other"
			fi
		done
	} >"$manifest.new"
	cmp -s "$manifest.new" "$manifest" 2>/dev/null && rm "$manifest.new" || mv "$manifest.new" "$manifest"
done
cat >"$SCRATCH/Cargo.toml" <<'T'
[workspace]
resolver = "3"
members = ["crates/*", "tests"]

[profile.dev]
opt-level = 1
overflow-checks = true
debug = 1

[profile.release]
overflow-checks = true
T
cd "$SCRATCH"
exec $GENTLY cargo "$@"
