# What nobody outside has to learn: this machine, who runs it, its addresses, paths and source files of ours. Read by check-binaries, check-answers and check-connected.
#
# Sets, for grep -E: $names, the operator's own ones, $machine, which has the addresses and paths too, and $unwanted, with our source files.
# No name stands here: it is the user's, the machine's, and whom git has commits be from. What the settings tell the world is no secret, if they were read before
# this. And what is shorter than four letters, or the same on many machines, would be found in any program.
# shellcheck shell=bash
# shellcheck disable=SC1091
. "$(dirname "${BASH_SOURCE[0]}")/../tools/paths.sh"
# The methods of our own are called at.hailey.diamondback.*, which docs/SURFACE.md names. Whoever looks takes these out first. In a program
# they stand right behind other words. And rustc compares a text of a known length 16 bytes at a time, so the first 16 of that name stand in its programs by themselves, with anything behind them.
# But `at.hailey.diamondbacks`, or a d that begins another word, is none of it.
without_our_methods() { sed -E -e 's/at\.hailey\.diamondback\b/our.own/g' -e 's/at\.hailey\.diamon([^d]|$)/our.own\1/g'; }
one_of() { grep . | sort -u | sed 's/[][\.*^$+?(){}|]/\\&/g' | paste -sd'|'; }
names=$(
	checkout=$(dirname "${BASH_SOURCE[0]}")
	mail=$(git -C "$checkout" config user.email || true)
	{ id -un && hostname && hostname | cut -d. -f1 && git -C "$checkout" config user.name || true; echo "$mail" && echo "${mail%@*}"; } |
		awk -v told="${HOSTNAME_PUBLIC:-} ${CONTACT_EMAIL:-} ${HANDLES:-}" 'length > 3 && !index(tolower(told), tolower($0))' |
		grep -vxiE 'root|user|admin|server|host|localhost|ubuntu|debian|fedora|diamondback' | one_of
) || true
addresses=$({ hostname -I | tr ' ' '\n' && ip -4 route show default | awk '{ print $3 }'; } | one_of)
# As they are, and without the home folder, as deploy/program leaves them (--remap-path-prefix). But not if that is one folder only: /diamondback/ can be in any of these programs.
places=$(
	for one in "$HOME" "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)" "$DIAMONDBACK_WORK" "$RATTLE_REPO"; do
		echo "$one/"
		[[ ${one#"$HOME"} != /*/* ]] || echo "${one#"$HOME"}/"
	done | one_of
)
machine="/home/|$places|\.ts\.net|$addresses${names:+|$names}"
unwanted="$machine|\.rt\b|[a-z_0-9]+\.rs\b|(^|[^.])crates/"
