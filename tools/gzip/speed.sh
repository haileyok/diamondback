#!/usr/bin/env bash
# CPU time per answer: crates/gzip under rustc, zlib at level 6 (the reference's), and klauspost/compress as cocoon uses it.
#
#   tools/gzip/speed.sh FOLDER [ROUNDS]
#
# FOLDER is from answers.mjs. Its kinds with names that end in k are of 1, 4, 16 and 64 KB. Run check.sh release first,
# since that builds the crate. Each number is the mean over the files of a kind, of the least of ROUNDS for each file.
# `cold` walks over 8 MB before each answer, as a server's other work might; `warm` doesn't. CPU names
# the processors, as taskset has them.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
work=${GZIP_WORK:-$DIAMONDBACK_WORK/gzip}
rounds=${2:-200}
export TMPDIR=$work/tmp RUSTUP_TOOLCHAIN=nightly-2026-08-15-x86_64-unknown-linux-gnu
pin="$GENTLY ${CPU:+taskset -c $CPU}"
built=$work/check-release
module=$work/speed
mkdir -p "$module/files"

ln -sfn "$(realpath "$1")"/*-*k "$module/files/"
$pin rustc --edition 2024 -C opt-level=3 -C codegen-units=1 -C target-cpu=x86-64-v3 -L "$built" --extern gzip="$built/libgzip.rlib" \
    -C link-arg=-l:libz.so.1 -o "$module/speed-rs" "$root/tools/gzip/speed.rs"
cp "$root/tools/gzip/speed.go" "$module/main.go"
cd "$module"
[ -e go.mod ] || printf 'module speed\n\ngo 1.26\n\nrequire github.com/klauspost/compress v1.19.2\n' > go.mod
GOPROXY=off GONOSUMDB='*' GONOSUMCHECK=1 GOFLAGS=-mod=mod GOTOOLCHAIN=local GOAMD64=v3 $pin go build -o speed-go .

for caches in warm cold; do
    echo "== $caches, load $(cut -d' ' -f1-3 /proc/loadavg)"
    { $pin ./speed-rs files "$rounds" $caches; $pin ./speed-go files "$rounds" $caches; } |
        python3 -I "$root/tools/gzip/speed.py"
    echo "   load after it $(cut -d' ' -f1-3 /proc/loadavg)"
done
