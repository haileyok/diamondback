#!/bin/bash
# Builds two servers for whoever tries whether a race can be lost, from this checkout, under rustc and with the real store:
#
#   tools/rig/races.sh       prints their paths
#
# pauses            the server as it is, but each batch waits for up to 25 ms before the store looks at it. A handler reads, works out a batch and submits it, and what happens in
#                   between has to be noticed. Usually that is a few microseconds, so a test from outside hardly ever hits it.
# pauses-unchecked  the same, and the store doesn't look at the rows that a batch expects.
#
# Run your test with the second one first. If it finds nothing there, it says nothing about the first either. A test of a new password against all that a session can do passed 650 rounds
# with the usual server, and 120 more without the checks that it was about. With pauses it failed within a few rounds.
#
# For the files of blobs there are two more, `plants.py pauses-files pauses-files-unpinned`, with the same RIG once this has run: a pause also before a file is removed, and as their control one
# where nobody minds that the file is being uploaded.
#
# What it doesn't show: a pause elsewhere, as between two looks at the store in one run, or after a batch. And the store still refuses a commit that doesn't follow on the last one, and
# whatever is for an account that is gone, so what those two hold up fails with neither server.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/tools/paths.sh"
export RIG=${RIG:-$DIAMONDBACK_WORK/rig/build}
mkdir -p "$(dirname "$RIG")/tmp"
"$root/tools/rig/build.py" --real store build >&2
python3 -B "$root/tools/rig/crash/plants.py" pauses pauses-unchecked >&2
echo "$(dirname "$RIG")/plants/pauses"
echo "$(dirname "$RIG")/plants/pauses-unchecked"
