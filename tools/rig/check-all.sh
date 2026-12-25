#!/bin/bash
# Runs the tests of all crates on this tree, under rustc, each with a folder of its own under $RIG_CHECK, and says which failed.
#
#   tools/rig/check-all.sh [--since REVISION] [NAME...]      say codec crypto token space data tree net surface store visitors
#
# With --since, a check is left out if nothing that it looks at has changed since then.
cd "$(dirname "$0")/../.." || exit
. tools/paths.sh
work=${RIG_CHECK:-$DIAMONDBACK_WORK/rig/check}
mkdir -p "$work/tmp" "$work/net"
export TMPDIR=$work/tmp CARGO_BUILD_JOBS=4
export CODEC_WORK=$work/codec CRYPTO_WORK=$work/crypto TOKEN_WORK=$work/token SPACE_WORK=$work/space DATA_WORK=$work/data TREE_SCRATCH=$work/tree SCRATCH=$work/surface
toolchain
export RUSTUP_TOOLCHAIN=nightly-2026-08-15 RUST_BACKTRACE=0

# `eprintln!` and its like panic when they can't write, and a panic ends the server. crates/say says more.
no_prints() {
	if grep -rnE '^[^/]*(\b(e?print(ln)?|dbg)!|\bstd(err|out)\(\))' crates/*/src --include='*.rt'; then
		echo "error: this ends the server when its log can't be written. Take say! from crates/say"
		return 1
	fi
}

run() {
	case $1 in
	say) no_prints && tools/rig/build.py --real store test -p say ;;
	codec) tools/codec/check.sh debug ;;
	crypto) tools/crypto/check.sh debug ;;
	token) tools/token/check.sh debug ;;
	space) tools/space/check.sh debug ;;
	data) tools/data/test.sh debug ;;
	tree) tools/tree/run.sh ;;
	net)
		tools/net/build.sh "$work/net" --test -Coverflow-checks=on -Awarnings &&
			for test in wire server; do
				gently rustc --edition 2024 -O -Coverflow-checks=on -Awarnings --test -L "$work/net" --extern http --extern http_wire --extern linux_shim \
					-o "$work/net/$test" "tools/net/tests/$test.rs" || return
			done &&
			for test in http_unit wire wire_contracts server; do gently "$work/net/$test" --test-threads 4 || return; done
		;;
	# Its stand-in for http goes with its shim. The real http is in the rig's own build.
	surface) STANDINS="http store" tools/surface/check.sh ;;
	store) tools/rig/build.py test -p rig_tests ;;
	visitors) tools/rig/crash/plants.py --look && tools/rig/build.py build && gently tools/rig/visitors.py ;;
	*) echo "no check $1" >&2; return 2 ;;
	esac
}

# What a check looks at.
looks_at() {
	local crates
	case $1 in
	codec) crates="encoding hash cbor car" ;;
	crypto) crates="encoding hash curve password" ;;
	token) crates="encoding hash cbor syntax json curve token" ;;
	space) crates="encoding hash cbor syntax json curve token space" ;;
	data) crates="encoding hash cbor syntax json lexicon" ;;
	tree) crates="encoding hash cbor car curve syntax mst repo" ;;
	net) echo tools/strip.py tools/paths.sh tools/net crates/http crates/http_wire; return ;;
	*) echo tools crates vectors; return ;;
	esac
	echo tools/strip.py tools/paths.sh "tools/$1" "vectors/$1" $(printf 'crates/%s ' $crates)
}

since=
[ "${1:-}" != --since ] || { since=$2; shift 2; }
[ $# -gt 0 ] || set -- say codec crypto token space data tree net surface store visitors
failed=()
for name in "$@"; do
	if [ -n "$since" ] && git diff --quiet "$since" -- $(looks_at "$name"); then
		echo "same    $name: nothing that it looks at has changed since $since"
		continue
	fi
	run "$name" >"$work/$name.log" 2>&1
	status=$?
	if [ $status != 0 ]; then
		# On a busy machine a test of times fails by chance.
		cp "$work/$name.log" "$work/$name.first.log"
		echo "        $name failed once: $(grep -hE '^error(\[|:)|^test .*FAILED' "$work/$name.log" | sort -u | head -4 | tr '\n' ';')"
		run "$name" >"$work/$name.log" 2>&1
		status=$?
	fi
	if [ $status = 0 ]; then
		echo "ok      $name: $(grep -h '^test result' "$work/$name.log" | awk '{p += $4; f += $6} END {print p " passed, " f " failed"}')"
	else
		failed+=("$name")
		# Above 128 it was a signal, and then the log may say nothing.
		echo "FAILED  $name: status $status, $work/$name.log"
		grep -E '^error|^test .*FAILED|panicked|^mismatch' "$work/$name.log" | head -8 | sed 's/^/        /'
	fi
done
[ ${#failed[@]} = 0 ]
