#!/usr/bin/env bash
# Compiles crates/mst, crates/repo and what they use with rustc, less what only Rattle has, and runs the tests of mst and repo:
# run.sh [ARGUMENTS OF cargo], which are "test -p tests" if there are none.
# With CONTRACTS=1 it runs the tests of contracts/ instead, which check the contracts of mst and repo at each call.
# Everything that it makes is in $TREE_SCRATCH. crates/store is stood in for, and crates/hash gets a counter around it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
. "$root/tools/paths.sh"
work=${TREE_SCRATCH:-$DIAMONDBACK_WORK/tree}/harness tests=tests spec=
if [ "${CONTRACTS:-}" = 1 ]; then
    work=$work-contracts tests=contracts spec=spec
fi
[ $# -gt 0 ] || set -- test -p $tests
toolchain
export RUSTUP_TOOLCHAIN=nightly-2026-08-15 TREE_VECTORS="$root/vectors/tree"
mkdir -p "$work"
ln -sfn "$here/standins" "$work/standins"
ln -sfn "$here/tests" "$work/tests"
ln -sfn "$here/contracts/spec" "$work/spec"
ln -sfn "$here/contracts/tests" "$work/contracts"

# crate CRATE PATH_OF_EACH_DEPENDENCY...
crate() {
    name=$1 folder=$1
    [ "$name" != hash ] || folder=hash_itself
    shift
    rm -rf "$work/$folder/src"
    python3 -I "$root/tools/strip.py" "$root/crates/$name/src" "$work/$folder/src"
    {
        printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\n' "$folder"
        for path; do echo "$(basename "$path") = { path = \"../$path\" }"; done
        # Some of it is there for proofs, like the labels of loops.
        printf '\n[lints.rust]\nunused = "allow"\n'
    } > "$work/$folder/Cargo.toml"
}
hash=standins/hash store=standins/store
crate encoding
crate hash
crate cbor encoding $hash
# The tests have CIDs as keys of maps.
sed -i 's/^#\[derive(Clone, Copy, PartialEq, Eq/&, PartialOrd, Ord, Hash, Debug/' "$work/cbor/src/cid.rs"
crate car cbor encoding
crate curve encoding $hash
crate syntax
crate mst cbor $hash $spec
crate repo car cbor curve $hash mst $spec $store syntax
sed "s/\"tests\"/\"$tests\"/" "$here/workspace.toml" > "$work/Cargo.toml"
if [ -n "$spec" ]; then
    sed -i 's/^members = \[/&"spec", /' "$work/Cargo.toml"
    python3 -I "$here/contracts/instrument.py" "$root/crates/mst/src" "$here/contracts/mst" "$work/mst/src"
    python3 -I "$here/contracts/instrument.py" "$root/crates/repo/src" "$here/contracts/repo" "$work/repo/src"
fi
cd "$work"
exec $GENTLY cargo "$@"
