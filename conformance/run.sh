#!/usr/bin/env bash
# Compare diamondback with the reference PDS in cocoon's conformance harness.
#
#   ./run.sh diff SERVER [differ's arguments]   fresh pair, then compare, e.g. -run 'repo/'
#   ./run.sh diff SERVER M1 [arguments]         only that milestone's scenarios (milestones/*.txt)
#   ./run.sh start SERVER                       fresh pair, and leave it up
#   ./run.sh restart SERVER                     new server, old data
#   ./run.sh stop | status | list | logs a|b|plc|net
#
# SERVER is a diamondback binary (or build/standin, see README.md).
#
# The harness is cocoon's, and nothing is written into its folder: this works in
# a copy, with builds, state and reports in SCRATCH. The built reference PDS is
# used where it is, and only read.
#
#   SCRATCH    default surface/conf in $DIAMONDBACK_WORK, see tools/paths.sh
#   HARNESS    cocoon's harness (default $COCOON/conformance)
#   REF        a reference PDS that the harness's pair/build-ref.sh has built, with
#              ref.built beside it (default $REFERENCE)
#   CONF_NAME  name of the pair (default diamondback)
#   CONF_PORT  first of four free ports (default 28100)
#   CPUS       processors of the pair (default: those that $GENTLY leaves, or all)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../tools/paths.sh"
SCRATCH=${SCRATCH:-$DIAMONDBACK_WORK/surface/conf}
HARNESS=${HARNESS:-$COCOON/conformance}
REF=${REF:-$REFERENCE}
export CONF_NAME=${CONF_NAME:-diamondback} CONF_PORT=${CONF_PORT:-28100}
export CONF_HOME=$SCRATCH/home CPUS=${CPUS:-$(processors)} TMPDIR=$SCRATCH/tmp
export CGO_ENABLED=1
copy=$SCRATCH/harness
die() { echo "run.sh: $*" >&2; exit 1; }

prepare() {
	mkdir -p "$CONF_HOME" "$TMPDIR" "$copy"
	[[ -f $(dirname "$REF")/ref.built ]] || die "$REF isn't a built reference PDS"
	cmp -s "$HARNESS/pair/plc.mjs" "$REF/packages/dev-env/conformance-plc.mjs" ||
		die "the harness's PLC directory differs from the one in $REF, which this doesn't change: let cocoon's own run.sh update it, or set REF to a copy"
	cp "$(dirname "$REF")/ref.built" "$CONF_HOME/ref.built"
	ln -sfn "$REF" "$CONF_HOME/atproto" # the differ reads the lexicons there
	rsync -a --delete "$HARNESS/" "$copy/"
	{ echo; cat "$here/allow.yaml"; } >>"$copy/allow.yaml"
	git -C "$HARNESS" log -1 --format='harness: cocoon %h (%cs)'
	# The check signs up twice with one handle, the second time with a bad
	# signature. We look at the handle first, before we ask anybody for the
	# issuer's key, so that control would fail for the wrong reason. It gets a
	# handle and an email address of its own.
	sed -i -e 's|^\t\thandle := fmt.Sprintf("mover%s%d.%s", run, len(sub), host)$|\t\twho := len(sub)\n\t\tif tamper {\n\t\t\twho = 1\n\t\t}\n\t\thandle := fmt.Sprintf("mover%s%d.%s", run, who, host)|' \
		-e 's|fmt.Sprintf("mover%s%d@%s", run, len(sub), host)|fmt.Sprintf("mover%s%d@%s", run, who, host)|' "$copy/cmd/check/main.go"
	[[ $(grep -c 'run, who, host)' "$copy/cmd/check/main.go") == 2 ]] || die "cmd/check/main.go has changed: look at the edits in prepare()"
	# Three more changes: build_ref would write into the shared reference, docker
	# is given its real path, and servers run at the lowest priority.
	sed -i -e 's|^build_ref() .*|build_ref() { :; }|' -e "s|^REF=.*|REF=$(readlink -f "$REF")|" \
		-e 's|exec taskset -c|exec nice -n 19 taskset -c|' "$copy/pair.sh"
	[[ $(grep -c '^build_ref() { :; }$\|exec nice -n 19 taskset\|^REF=/' "$copy/pair.sh") == 3 ]] ||
		die "pair.sh has changed: look at the edits in prepare()"
	# The harness is also the proxy in front, which names the client of each
	# request, but for a few. Ours refuses those.
	local name='"X-Forwarded-For"' client='"192.0.2.1"'
	sed -i "s|^\treq.Header = hdr\$|&\n\tif hdr.Get($name) == \"\" {\n\t\thdr.Set($name, $client)\n\t}|" "$copy/side.go"
	sed -i "s|DialOptions{Host: s.Host}|DialOptions{Host: s.Host, HTTPHeader: http.Header{$name: {$client}}}|" "$copy/hose.go"
	sed -i "s|^\th.Set(\"X-Forwarded-Proto\", \"https\")\$|&\n\th.Set($name, $client)|" "$copy/cmd/check/main.go"
	[[ $(cat "$copy"/{side,hose,cmd/check/main}.go | grep -c "$client") == 3 ]] ||
		die "side.go, hose.go or cmd/check has changed: look at the edits in prepare()"
}

pack() { # server
	[[ -f ${1:-} ]] || die "no server binary at '${1:-}'"
	(cd "$here" && CGO_ENABLED=0 gently go build -o "$SCRATCH/slot" ./slot)
	"$SCRATCH/slot" -pack "$1" -o "$SCRATCH/packed"
	export COCOON_BIN=$SCRATCH/packed
}

# The harness's own check covers both servers' way out to the internet. Its two
# "PAR" lines are OAuth, which is off without DIAMONDBACK_OAUTH.
check() {
	local out
	out=$(cd "$copy" && gently ./pair.sh check 2>&1) || true
	echo "$out"
	if echo "$out" | grep '^FAIL' | grep -qv '^FAIL b .*\(PAR from\|host that doesn'\''t resolve\)'; then
		die "the pair doesn't work, so a comparison would mean nothing"
	fi
}

# A regular expression that matches exactly the scenarios in the given lists.
only() { # list...
	grep -hv '^#' "$@" | sed 's/[][\\.*+?(){}|^$]/\\&/g' | paste -sd'|' | sed 's/.*/^(&)$/'
}

cmd=${1:-}
shift || true
case $cmd in
diff)
	server=${1:-}
	shift || true
	if [[ -f $here/milestones/${1:-}.txt ]]; then
		list=$here/milestones/$1.txt
		shift
		set -- -run "$(only "$list")" "$@"
	fi
	prepare
	pack "$server"
	state=$CONF_HOME/state/$CONF_NAME
	mkdir -p "$state"
	(cd "$copy" && gently ./pair.sh restart)
	check
	set -a
	eval "$(cd "$copy" && ./pair.sh env)"
	set +a
	cd "$copy"
	gently go build -o "$state/differ" .
	"$state/differ" -list | grep -vxFf <(grep -hv '^#' "$here"/milestones/*.txt) | sed 's/^/in no milestone: /' || true
	exec $GENTLY "$state/differ" -out "$state" "$@"
	;;
start)
	prepare
	pack "${1:-}"
	cd "$copy"
	gently ./pair.sh restart
	;;
restart)
	pack "${1:-}"
	cd "$copy"
	gently ./pair.sh restart-b
	;;
stop | status | logs) cd "$copy" && exec ./pair.sh "$cmd" "$@" ;;
list)
	prepare >/dev/null
	cd "$copy" && gently go run . -list
	;;
*)
	sed -n '2,24p' "$0"
	exit 2
	;;
esac
