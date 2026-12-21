#!/bin/bash
# Builds crates/http and crates/http_wire with rustc, as a stand-in for the Rattle compiler.
#
#     tools/net/build.sh OUT [FLAG...]      flags go to every rustc, such as -Coverflow-checks=on
#     tools/net/build.sh OUT --test         builds what tests the crates from inside too: http_unit, and wire_contracts, http_wire's contracts on values (contracts/)
#
# rustc has to be on the PATH, or tools/paths.sh finds it.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
toolchain
out=$1
shift
tests=
if [ "${1:-}" = --test ]; then tests=1; shift; fi
rustc="$GENTLY rustc --edition 2024 -O $* -L $out --out-dir $out"
mkdir -p "$out/src"
# If something doesn't compile, nobody shall go on with what was made before.
rm -f "$out"/lib{linux_shim,hash,encoding,http_wire,http}.rlib "$out"/{http_unit,wire_contracts}
for crate in http_wire http; do
    python3 "$root/tools/strip.py" "$root/crates/$crate/src" "$out/src/$crate"
done
$rustc --crate-type rlib --crate-name linux_shim "$root/tools/net/shim/linux_shim.rs"
$rustc --crate-type rlib --crate-name hash "$root/tools/net/standins/hash.rs"
$rustc --crate-type rlib --crate-name encoding "$root/tools/net/standins/encoding.rs"
$rustc --crate-type rlib --crate-name http_wire "$out/src/http_wire/lib.rs"
uses="--extern http_wire --extern linux_shim --extern hash --extern encoding"
$rustc --crate-type rlib --crate-name http $uses "$out/src/http/lib.rs"
if [ -n "$tests" ]; then
    $rustc --test --crate-name http_unit $uses "$out/src/http/lib.rs"
    # A copy, in which each file has its checks as a module, so that they reach what isn't public
    copy=$out/src/wire_contracts
    rm -rf "$copy" && cp -r "$out/src/http_wire" "$copy" && cp "$root/tools/net/contracts/spec.rs" "$copy/"
    for file in "$root"/tools/net/contracts/*.rs; do
        name=$(basename "$file")
        [ "$name" != spec.rs ] || continue
        cp "$file" "$copy/contract_$name"
        printf '\n#[cfg(test)]\n#[path = "contract_%s"]\npub(crate) mod contract;\n' "$name" >> "$copy/$name"
    done
    printf '\n#[cfg(test)]\nmod spec;\n' >> "$copy/lib.rs"
    $rustc --test --crate-name wire_contracts "$copy/lib.rs"
fi
