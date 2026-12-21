#!/usr/bin/env bash
# Compiles hash, curve and password with rustc, and runs their tests against vectors/crypto.
#
#   tools/crypto/check.sh [debug|release|bench|time]
#   tools/crypto/check.sh rattle-time COMPILER [PLANTED]
#
# debug has overflow checks on. time compares what signing does for very different secrets, instruction by instruction, which takes
# some minutes. rustc accepting this says nothing about what `rattle` does with it, so rattle-time compares the same in what that
# compiler makes at -O3. It is about this small program: elsewhere the compiler may inline the same functions in another way.
# PLANTED is a file of `sed` commands for crates/curve/src/group.rt, to see that a leak would be found, such as time/planted-branch.sed.
set -euo pipefail

mode=${1:-debug}
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
work=${CRYPTO_WORK:-$DIAMONDBACK_WORK/crypto}
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=nightly-2026-08-15-x86_64-unknown-linux-gnu
out=$work/rustc-$mode
mkdir -p "$TMPDIR" "$out"
pin="$GENTLY ${CRYPTO_CPUS:+taskset -c $CRYPTO_CPUS}"

flags="--edition 2024 -A dead_code -A unused_imports -A unused_labels -L $out"
case $mode in
    debug) flags="$flags -C opt-level=2 -C overflow-checks=on -C debug-assertions=on" ;;
    *) flags="$flags -C opt-level=3 -C codegen-units=1 ${CRYPTO_RUSTFLAGS:-}" ;;
esac

if [ "$mode" = rattle-time ]; then
    compiler=$(realpath "${2:?which compiler?}")
    # A tree of its own, since compile.py takes the crates beside it.
    rm -rf "$out/tree"
    mkdir -p "$out/tree/crates/timing/src" "$out/tree/tools/rattle" "$out/box"
    cp -r "$root"/crates/{encoding,hash,curve} "$out/tree/crates/"
    cp "$root/tools/rattle/compile.py" "$out/tree/tools/rattle/"
    cp "$root/tools/paths.py" "$out/tree/tools/"
    cp "$root/tools/crypto/time/open.rs" "$out/tree/crates/curve/src/open.rt"
    sed -i 's/^mod der;/&\npub mod open;/' "$out/tree/crates/curve/src/lib.rt"
    if [ -n "${3:-}" ]; then
        sed -i -f "$3" "$out/tree/crates/curve/src/group.rt"
        ! cmp -s "$root/crates/curve/src/group.rt" "$out/tree/crates/curve/src/group.rt" || { echo "$3 changes nothing" >&2; exit 1; }
    fi
    sed '0,/^use /s//#![dialect(Rust)]\n\nuse /' "$root/tools/crypto/time/main.rs" > "$out/tree/crates/timing/src/main.rt"
    cat > "$out/tree/crates/timing/BUILD.bazel" <<'EOF'
rattle_binary(
    name = "timing",
    deps = [
        "//crates/curve",
        "//crates/hash",
        "@rattle//library/std",
    ],
)
EOF
    python3 "$out/tree/tools/rattle/compile.py" "$compiler" --out "$out/compiled" --optimize 3 --link --jobs 4 timing
    install -m 755 "$out/compiled/timing.link" "$out/box/timing"
    $pin rustc $flags -o "$out/box/trace" "$root/tools/crypto/time/trace.rs"
    # What Rattle makes has no bounds checks, so it runs where it can reach nothing.
    exec $pin bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --ro-bind /usr /usr --symlink usr/lib /lib \
        --symlink usr/lib64 /lib64 --dev /dev --proc /proc --tmpfs /tmp --ro-bind "$out/box" /box /box/trace /box/timing
fi

crates=${CRYPTO_CRATES:-encoding hash curve password}
externs=""
for crate in $crates; do
    rm -rf "$out/src/$crate"
    python3 "$root/tools/strip.py" "$root/crates/$crate/src" "$out/src/$crate"
    $pin rustc $flags --crate-type rlib --crate-name "$crate" -o "$out/lib$crate.rlib" $externs "$out/src/$crate/lib.rs"
    # Tests of what a crate keeps to itself, compiled into it.
    inner="$root/tools/crypto/tests/inner/$crate.rs"
    if [ -e "$inner" ] && [ "$mode" != bench ] && [ "$mode" != time ] && [[ "${CRYPTO_ONLY:-$crate}" = "$crate" ]]; then
        rm -rf "$out/src/$crate-inner"
        cp -r "$out/src/$crate" "$out/src/$crate-inner"
        cp "$inner" "$out/src/$crate-inner/inner_tests.rs"
        echo "mod inner_tests;" >> "$out/src/$crate-inner/lib.rs"
        $pin rustc $flags --test --crate-name "${crate}_inner" -o "$out/$crate-inner" $externs "$out/src/$crate-inner/lib.rs"
        echo "== $crate, inside ($mode)"
        VECTORS="$root/vectors/crypto" $pin "$out/$crate-inner" ${CRYPTO_ARGS:---nocapture --test-threads 4}
    fi
    externs="$externs --extern $crate=$out/lib$crate.rlib"
done

if [ "$mode" = time ]; then
    python3 "$root/tools/strip.py" "$root/crates/curve/src" "$out/src/curve-open"
    cp "$root/tools/crypto/time/open.rs" "$out/src/curve-open/open.rs"
    echo "pub mod open;" >> "$out/src/curve-open/lib.rs"
    $pin rustc $flags --crate-type rlib --crate-name curve -o "$out/libcurve.rlib" $externs "$out/src/curve-open/lib.rs"
    $pin rustc $flags -C target-feature=+crt-static --crate-name time -o "$out/time" $externs "$root/tools/crypto/time/main.rs"
    $pin rustc $flags -o "$out/trace" "$root/tools/crypto/time/trace.rs"
    $pin "$out/trace" "$out/time"
    exit
fi

for test in "$root"/tools/crypto/tests/*.rs; do
    name=$(basename "$test" .rs)
    if [ -n "${CRYPTO_ONLY:-}" ]; then
        [ "$name" = "$CRYPTO_ONLY" ] || continue
    elif [ "$name" != bench ] && [[ " $crates " != *" $name "* ]]; then
        continue
    elif [ "$mode" = bench ]; then
        [ "$name" = bench ] || continue
    else
        [ "$name" != bench ] || continue
    fi
    kind=$([ "$name" = bench ] || echo --test)
    $pin rustc $flags $kind --crate-name "$name" -o "$out/$name" $externs "$test"
    echo "== $name ($mode)"
    [ "$name" != bench ] || CRYPTO_ARGS=" "
    export SIGNED_BY_US=$out/signed-by-us.txt
    rm -f "$SIGNED_BY_US"
    VECTORS="$root/vectors/crypto" $pin "$out/$name" ${CRYPTO_ARGS:---nocapture --test-threads 4}
    # Go (atmos, and crypto/ecdsa for P-256's own nonces) reads what we signed.
    if [ -e "$SIGNED_BY_US" ]; then
        (cd "$root/vectors/crypto/gen" && GOPROXY=off GOFLAGS=-mod=mod GONOSUMDB='*' GOCACHE=$work/go-cache GOTMPDIR=$TMPDIR \
            $pin go run . check < "$SIGNED_BY_US")
    fi
done
