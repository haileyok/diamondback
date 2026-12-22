#!/usr/bin/env bash
# CPU time per request: diamondback, the reference PDS and cocoon, in one container that has no way out.
#
#   run.sh build                 our server with optimisation, and cocoon as it is in $COCOON
#   run.sh start                 fresh servers with empty stores
#   run.sh measure [ARGUMENTS]   the driver, see main.go; needs fresh servers, since it makes its accounts itself
#   run.sh profile [ARGUMENTS]   where our server's time goes, for each kind; the arguments are the driver's. It starts servers of its own
#   run.sh compare BEFORE AFTER [ARGUMENTS]   two builds of our server on one core, asked by turns. A build against itself shows what is only noise
#   run.sh rattle PROGRAM [ARGUMENTS]   the reference, $SERVER and what Rattle's compiler made of the same commit. The container loses its network
#                                first, since that program has no bounds checks: it must reach nobody, and nobody but the driver may reach it
#                                With WATCH=1 also where that program's time goes, which any static program can be asked (sampler/stops.c)
#   run.sh toggle [WRITES]       does a write get dearer the more there were? See toggle.go
#   run.sh stop
#
# several.sh puts any number of builds beside each other, steps.sh counts instructions, and start.py says how long a start takes.
# The pair comes from conformance/run.sh; cocoon is put beside it here. docs/PERFORMANCE.md has the results.
#
#   SCRATCH    builds and state (default $DIAMONDBACK_WORK/crypto/perf, see tools/paths.sh). It must be on a real disk.
#   SERVER     another binary of ours, instead of the one from `build`
#   COCOON     a checkout of cocoon, only read (default cocoon, beside this one). Empty: without it.
#   OURS_ENV   more NAME=value words for our server
#   CORE       the core that the servers run on (default 5). Nothing else should run there
#   DRIVER     the cores of the driver (default 6-11)
#   CPUS       the cores of everything else (default: those that $GENTLY leaves, or all)
#   CONF_NAME, CONF_PORT   as in conformance/run.sh; another name and another SCRATCH make a second set beside the first
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
. "$root/tools/paths.sh"
# Without cocoon among the servers the harness is still its own.
[[ -z $COCOON ]] || export HARNESS=${HARNESS:-$COCOON/conformance}
SCRATCH=${SCRATCH:-$DIAMONDBACK_WORK/crypto/perf}
SERVER=${SERVER:-$SCRATCH/build/target/release/diamondback}
export CONF_NAME=${CONF_NAME:-crypto-perf} CONF_PORT=${CONF_PORT:-28500}
CORE=${CORE:-5}
DRIVER=${DRIVER:-6-11}
CPUS=${CPUS:-$(processors)}
C=cocoon-conf-$CONF_NAME
state=$SCRATCH/conf/home/state/$CONF_NAME
# Without the samples of the run before, or they would pass for this one's if it fails.
drive() {
	rm -f "$state/raw.json"
	inside nice -n 19 taskset -c "$DRIVER" /state/bin/perf -core "$CORE" -out /state/raw.json "$@"
}
# A server of ours behind the slot in this folder: NAME=URL=HOST=PID. It is asked directly, since the slot only passes bytes on.
ours() { # folder, name, whether the slot is to be counted too
	local pid address
	read -r pid address < <(sed -n 's/^.* pid \([0-9]*\) on \([0-9.:]*\), published.*/\1 \2/p' "$state/logs/$1.log" | tail -1) || die "our server's address isn't in $state/logs/$1.log"
	echo "$2=http://$address=$1.zz=$pid${3:+,$(cat "$state/run/$1.pid")}"
}
inside() { docker exec "$C" "$@"; }
die() { echo "run.sh: $*" >&2; exit 1; }

# Like the spawn of the harness's pair.sh.
spawn() { # name, folder, command...
	local name=$1 folder=$2
	shift 2
	docker exec -d -w "$folder" "$C" sh -c 'echo $$ >/state/run/'"$name"'.pid; exec nice -n 19 taskset -c '"$CPUS"' "$@" >>/state/logs/'"$name"'.log 2>&1' sh "$@"
}

wait_for() { # address in the container
	for _ in $(seq 1 300); do
		inside /state/bin/perf -get "$1" >/dev/null 2>&1 && return
		sleep 0.1
	done
	die "nothing answers at $1; logs are in $state/logs"
}

# In braces, so that bash has read all of it before it starts, and an edit meanwhile does no harm.
{
case ${1:-} in
build)
	RIG=$SCRATCH/build RUSTFLAGS="-Awarnings -C target-cpu=x86-64-v3" python3 "$root/tools/rig/build.py" --real store build --release -p diamondback
	if [[ -n $COCOON ]]; then
		rm -rf "$SCRATCH/cocoon"
		mkdir -p "$SCRATCH/cocoon"
		git -C "$COCOON" archive HEAD | tar -x -C "$SCRATCH/cocoon"
		git -C "$COCOON" log -1 --format='%h of %cs' >"$SCRATCH/cocoon.version"
		# As pair.sh builds it.
		(cd "$SCRATCH/cocoon" && CGO_ENABLED=1 CGO_CFLAGS="-g -O2 -DHAVE_FDATASYNC=1" gently go build -p 4 -ldflags "-X main.Version=conformance" -o "$SCRATCH/cocoon.bin" ./cmd/cocoon)
	fi
	;;
start)
	mkdir -p "$SCRATCH/conf"
	docker rm -f "$C" >/dev/null 2>&1 || true
	rm -rf "${state:?}/c" # pair.sh knows only a and b
	SCRATCH=$SCRATCH/conf COCOON_ENV="DIAMONDBACK_RATE_LIMITS=false DIAMONDBACK_LOOPS=1 ${OURS_ENV:-}" "$root/conformance/run.sh" start "$SERVER"
	(cd "$here" && CGO_ENABLED=0 gently go build -o "$state/bin/perf" .)
	third=${THIRD:-${COCOON:+$SCRATCH/cocoon.bin}}
	[[ -n $third ]] || exit 0
	# The harness's internet gets to know c.zz too, or cocoon couldn't check its own handles.
	inside sh -c 'p=$(cat /state/run/net.pid); kill $p; while kill -0 $p 2>/dev/null; do sleep 0.1; done'
	spawn net /state /state/bin/confnet -ca /state/ca.pem -zone zz \
		-backends "a.zz=http://127.0.0.1:3000,b.zz=http://127.0.0.1:3001,c.zz=http://127.0.0.1:3002,plc.zz=http://127.0.0.1:2582"
	wait_for http://127.0.0.1:9000/health
	if [[ -n ${BOXED:-} ]]; then
		for net in $(docker inspect -f '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}' "$C"); do docker network disconnect "$net" "$C"; done
		[[ $(inside cat /proc/net/dev | sed -n '3,$s/:.*//p' | tr -d ' ') == lo ]] || die "the container still has a network"
	fi
	mkdir -p "$state/c/data"
	cp "$third" "$state/bin/third"
	inside /state/bin/third create-rotation-key --out /state/c/rotation.key >/dev/null
	inside /state/bin/third create-private-jwk --out /state/c/jwk.key >/dev/null
	# The same settings as start_cocoon in pair.sh.
	spawn c /state/c env -i PATH=/bin SSL_CERT_FILE=/state/ca.pem \
		COCOON_ADDR=":3002" COCOON_HOSTNAME=c.zz COCOON_DID=did:web:c.zz COCOON_ADMIN_PASSWORD=conf-admin \
		COCOON_DB_TYPE=sqlite COCOON_DB_NAME=/state/c/data/cocoon.db COCOON_ROTATION_KEY_PATH=/state/c/rotation.key COCOON_JWK_PATH=/state/c/jwk.key \
		COCOON_SESSION_SECRET=conformance-session-secret-0123456789 COCOON_BLOB_UPLOAD_LIMIT=5242880 \
		COCOON_PLC_URL=https://plc.zz COCOON_CONTACT_EMAIL=contact@conf.zz COCOON_REQUIRE_INVITE=false \
		COCOON_FALLBACK_PROXY=did:web:appview.zz#bsky_appview COCOON_MOD_PROXY=did:web:mod.zz#atproto_labeler \
		COCOON_SMTP_HOST=127.0.0.1 COCOON_SMTP_PORT=1025 COCOON_SMTP_USER=conf COCOON_SMTP_PASS=conf COCOON_SMTP_EMAIL=noreply@conf.zz COCOON_SMTP_NAME=conf \
		COCOON_LOG_LEVEL=info ${COCOON_MORE:-} /state/bin/third run
	wait_for http://127.0.0.1:3002/xrpc/_health
	;;
measure)
	shift
	servers=("reference=http://127.0.0.1:3000=a.zz=$(cat "$state/run/a.pid")" "$(ours b diamondback with-slot)")
	[[ ! -e $state/run/c.pid ]] || servers+=("cocoon=http://127.0.0.1:3002=c.zz=$(cat "$state/run/c.pid")")
	for words in "${servers[@]}"; do
		one=${words##*=}
		echo "${words%%=*}: process $one is $(inside cat "/proc/${one%%,*}/comm")"
	done
	drive "$@" "${servers[@]}"
	echo "samples: $state/raw.json"
	;;
profile)
	shift
	# With frame pointers, which cost a little. Our dependencies have none, and rustc's own library was built with them.
	RIG=$SCRATCH/build-frames RUSTFLAGS="-Awarnings -C target-cpu=x86-64-v3 -C force-frame-pointers=yes" \
		python3 "$root/tools/rig/build.py" --real store build --release -p diamondback >/dev/null
	gcc -O2 -Wall -Wextra -shared -fPIC -o "$SCRATCH/sampler.so" "$here/sampler/sampler.c"
	# The harness runs one file as the server, with only the settings that it knows.
	printf '#!/bin/sh\nLD_PRELOAD=/state/bin/sampler.so SAMPLES=/state/samples exec /state/bin/diamondback\n' >"$SCRATCH/sampled.sh"
	docker rm -f "$C" >/dev/null 2>&1 || true
	mkdir -p "$state/bin"
	cp "$SCRATCH/sampler.so" "$SCRATCH/build-frames/target/release/diamondback" "$state/bin/"
	COCOON= SERVER=$SCRATCH/sampled.sh "$0" start
	"$0" measure "$@"
	pid=$(sed -n 's/^.* pid \([0-9]*\) on .*, published.*/\1/p' "$state/logs/b.log" | tail -1)
	inside cat "/proc/$pid/maps" >"$state/maps"
	python3 "$here/profile.py" "$state/samples" "$state/maps" "$state/bin/diamondback" "$state/raw.json" >"$SCRATCH/profile.txt"
	echo "profile: $SCRATCH/profile.txt"
	;;
compare)
	before=$2 after=$3
	shift 3
	# The second one takes cocoon's place beside the pair.
	(cd "$root/conformance" && CGO_ENABLED=0 gently go build -o "$SCRATCH/slot" ./slot)
	"$SCRATCH/slot" -pack "$after" -o "$SCRATCH/after.packed"
	THIRD=$SCRATCH/after.packed COCOON_MORE="DIAMONDBACK_RATE_LIMITS=false DIAMONDBACK_LOOPS=1 ${OURS_ENV:-}" SERVER=$before "$0" start
	drive "$@" "$(ours b before)" "$(ours c after)"
	python3 "$here/compare.py" "$state/raw.json"
	;;
rattle)
	program=$2
	shift 2
	(cd "$root/conformance" && CGO_ENABLED=0 gently go build -o "$SCRATCH/slot" ./slot)
	packed=$program
	if [[ -n ${WATCH:-} ]]; then
		gcc -O2 -Wall -Wextra -static -o "$SCRATCH/stops" "$here/sampler/stops.c"
		packed=$SCRATCH/watched.sh
		printf '#!/bin/sh\nexec /state/bin/stops /state/samples /state/bin/watched\n' >"$packed"
		docker rm -f "$C" >/dev/null 2>&1 || true
		mkdir -p "$state/bin"
		cp "$SCRATCH/stops" "$state/bin/stops"
		cp "$program" "$state/bin/watched"
	fi
	"$SCRATCH/slot" -pack "$packed" -o "$SCRATCH/rattle.packed"
	BOXED=1 THIRD=$SCRATCH/rattle.packed COCOON_MORE="DIAMONDBACK_RATE_LIMITS=false DIAMONDBACK_LOOPS=1 ${OURS_ENV:-}" "$0" start
	# What runs is what was meant to run, or a build would be measured against itself.
	for pair in "b=$SERVER" "c=$program"; do
		read -r pid _ < <(ours "${pair%%=*}" x | sed 's/.*=//')
		[[ $(inside sha256sum "/proc/$pid/exe" | cut -d' ' -f1) == $(sha256sum <"${pair#*=}" | cut -d' ' -f1) ]] || die "process $pid isn't ${pair#*=}"
		echo "process $pid is ${pair#*=}"
	done
	drive "$@" "reference=http://127.0.0.1:3000=a.zz=$(cat "$state/run/a.pid")" "$(ours b diamondback)" "$(ours c rattle)"
	python3 "$here/table.py" "$state/raw.json"
	[[ -z ${WATCH:-} ]] || python3 "$here/stops.py" "$state/samples" "$program" "$state/raw.json"
	;;
toggle)
	COCOON= "$0" start
	"$0" measure -small -skip reference -toggle "${2:-8000}"
	;;
stop) docker rm -f "$C" >/dev/null ;;
*)
	sed -n '2,24p' "$0"
	exit 2
	;;
esac
exit
}
