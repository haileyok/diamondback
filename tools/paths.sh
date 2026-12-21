# Where things are, for the scripts of this repository. From bash: `. "$root/tools/paths.sh"`. tools/paths.py is the same for Python.
#
# Each of these can be set in the environment. If rattle, atproto and cocoon lie beside this checkout, none has to be:
#
#   RATTLE_REPO        a checkout of github.com/anthropics/rattle, built      rattle, beside this checkout
#   REFERENCE          a built checkout of github.com/bluesky-social/atproto  atproto, beside it
#   COCOON             a checkout of github.com/haileyok/cocoon               cocoon, beside it
#   DIAMONDBACK_WORK   builds, logs, caches and state                         ~/.cache/diamondback
#   RATTLE_ENV         a file that puts cargo, rustc and bazel on the PATH    $DIAMONDBACK_WORK/toolchain/env.sh. If it isn't there, what is on the PATH is used
#   COMPILER           Rattle's compiler                                     $RATTLE_REPO/rattle/build/rattle
#   GENTLY             words before each heavy command, such as "taskset -c 0-7 nice -n 19"    none
#
# It defines
#
#   toolchain          a function that reads $RATTLE_ENV, if that exists. Call it before cargo, rustc or bazel
#   gently COMMAND..   a function that runs a command with $GENTLY before it. `exec` needs the variable: exec $GENTLY COMMAND
#   processors         a function that prints which processors $GENTLY leaves to a command, as in `taskset -c`. A container doesn't get them from who starts it
#
# The first three are exported. So a script that copies this repository into a folder and runs it there still finds what is beside the original.
# DIAMONDBACK_WORK isn't: the server takes each variable that begins with DIAMONDBACK_ for a setting, and doesn't start if it doesn't know one.
# shellcheck shell=bash
beside=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)
export RATTLE_REPO=${RATTLE_REPO:-$beside/rattle} REFERENCE=${REFERENCE:-$beside/atproto} COCOON=${COCOON-$beside/cocoon}
unset beside
DIAMONDBACK_WORK=${DIAMONDBACK_WORK:-$HOME/.cache/diamondback}
RATTLE_ENV=${RATTLE_ENV:-$DIAMONDBACK_WORK/toolchain/env.sh}
COMPILER=${COMPILER:-$RATTLE_REPO/rattle/build/rattle}
GENTLY=${GENTLY:-}

toolchain() {
	[ -f "$RATTLE_ENV" ] || return 0
	local rattle=$RATTLE_REPO
	# shellcheck disable=SC1090
	. "$RATTLE_ENV"
	export RATTLE_REPO=$rattle # that file may name another one
}

gently() { $GENTLY "$@"; }

processors() { gently sh -c 'taskset -cp $$' | sed 's/.*: *//'; }
