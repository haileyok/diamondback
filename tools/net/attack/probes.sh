#!/bin/bash
# tools/net/attack/probes.sh FOLDER [CPUS]: builds probes.rs, limits.rs and starved.rs with rustc and runs all their tests, in about 7 minutes. It fails if one does. FOLDER is what tools/net/build.sh made,
# and gets the programs. One test at a time, since they measure time and memory, and each test of starved.rs in a process of its own, from which it takes all descriptors.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); out=$(realpath "$1"); failed=0
. "$here/../../paths.sh"
toolchain
on="$GENTLY taskset -c ${2:-0-3}"
for name in probes limits starved; do
    rm -f "$out/$name"
    $on rustc --edition 2024 -O -Coverflow-checks=on -Awarnings --test -L "$out" --extern http --crate-name $name -o "$out/$name" "$here/$name.rs"
done
# Each run has a loopback of its own. idle_20000 needs most of the ports that a client can have, and on the machine's own loopback others' tests have some of them.
run() { "$here/../../limited" -m 8 -t 600 $on bwrap --dev-bind / / --unshare-net --unshare-pid --proc /proc --die-with-parent "$@" --test-threads 1 || failed=1; }
run "$out/probes"
run "$out/limits"
tests=$("$out/starved" --list | sed -n 's/: test$//p')
[ -n "$tests" ] || failed=1
for test in $tests; do run "$out/starved" --exact "$test"; done
[ $failed = 0 ] && echo "probes, limits and starved: all pass" || { echo "FAILED"; exit 1; }
