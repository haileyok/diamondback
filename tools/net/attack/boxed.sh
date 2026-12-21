#!/bin/bash
# tools/net/attack/boxed.sh [-e NAME=VALUE]... FILE... -- COMMAND [ARGUMENT...]: runs COMMAND in a box without a network or our files, but for copies of the
# FILEs in /box, its folder. A program of Rattle's compiler runs only in here; those of compiled.sh refuse to start where BOXED isn't set.
#
#	boxed.sh $OUT/fuzz -- ./fuzz SEED SECONDS CLIENTS                                    the fuzzer against its own server
#	boxed.sh -e SERVER=/box/server $OUT/fuzz FOLDER/server -- ./fuzz SEED SECONDS CLIENTS    or against Rattle's
#	boxed.sh posts FOLDER/posting -- ./posts ./posting THREADS SECONDS SEED               the client and the egress proxy
#
# CPUS says on which processors it runs (0-3), and MEMORY and TIME how many GB (16) and seconds (900) all of it gets.
#
# First it says which programs it runs: the start of their SHA-256 and when they were made. A build that failed leaves an old one at its path.
set -e
box=$(mktemp -d); trap 'rm -rf "$box"' EXIT
. "$(dirname "$0")/../../paths.sh"
extra=()
while [ "$1" = -e ]; do extra+=(--setenv "${2%%=*}" "${2#*=}"); shift 2; done
while [ "$1" != -- ]; do [ $# -gt 1 ] || { echo "no -- COMMAND" >&2; exit 2; }; cp "$1" "$box/"; chmod +x "$box/${1##*/}"
    case $1 in *.py) ;; *) echo "box: ${1##*/} is $(sha256sum "$1" | cut -c1-12) of $(date -u -r "$1" '+%F %T'), $(realpath "$1")" >&2 ;; esac; shift; done
shift
"$(dirname "$0")/../../limited" -m "${MEMORY:-16}" -t "${TIME:-900}" $GENTLY taskset -c "${CPUS:-0-3}" bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --setenv BOXED 1 "${extra[@]}" \
    --ro-bind /usr /usr --ro-bind-try /nix /nix --ro-bind-try "$(dirname "$RATTLE_ENV")" "$(dirname "$RATTLE_ENV")" \
    --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin --dev /dev --proc /proc --tmpfs /tmp --bind "$box" /box --chdir /box "$@"
