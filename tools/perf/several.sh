#!/usr/bin/env bash
# Several servers side by side in one container without a way out, on one core, asked by turns: builds of ours, cocoon, and the reference.
#
#   several.sh OUT.json NAME=PROGRAM... [-- ARGUMENTS OF THE DRIVER]     see main.go for those
#
# A build beside itself under another name shows what is only noise. A PROGRAM whose name begins with `cocoon` is a build of that, and all others are ours.
# One from before 2026-12-19 gets a name that begins with `old`: it doesn't know two of the settings. Then compare.py or table.py reads OUT.json.
#
#   REFERENCE_TOO  also the reference PDS, which takes most of the time
#   KEEP           leave the container up
#   RUNS           the program that the first one starts, if that is a script (steps.sh)
# and SCRATCH, CORE, DRIVER, CPUS, CONF_NAME and CONF_PORT as in run.sh.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
. "$root/tools/paths.sh"
export SCRATCH=${SCRATCH:-$DIAMONDBACK_WORK/crypto/several} CONF_NAME=${CONF_NAME:-crypto-several} CONF_PORT=${CONF_PORT:-28520}
CORE=${CORE:-5} DRIVER=${DRIVER:-6-11} CPUS=${CPUS:-$(processors)}
C=cocoon-conf-$CONF_NAME
state=$SCRATCH/conf/home/state/$CONF_NAME
letters=(b c d e f g h)
die() { echo "several.sh: $*" >&2; exit 1; }
inside() { docker exec "$C" "$@"; }

[[ $# -ge 2 ]] || { sed -n '2,15p' "$0"; exit 2; }
out=$1 && shift
programs=()
while [[ $# -gt 0 && $1 != -- ]]; do
	[[ -x ${1#*=} ]] || die "no program at ${1#*=}"
	programs+=("$1") && shift
done
shift || true
[[ ${#programs[@]} -le ${#letters[@]} && ${programs[0]} != cocoon* ]] || die "at most ${#letters[@]}, and the first one has to be ours"

spawn() { # name, folder, command...
	local name=$1 folder=$2
	shift 2
	docker exec -d -w "$folder" "$C" sh -c 'echo $$ >/state/run/'"$name"'.pid; exec nice -n 19 taskset -c '"$CPUS"' "$@" >>/state/logs/'"$name"'.log 2>&1' sh "$@"
}
wait_for() {
	for _ in $(seq 1 300); do
		inside /state/bin/perf -get "$1" >/dev/null 2>&1 && return
		sleep 0.1
	done
	die "nothing answers at $1; logs are in $state/logs"
}
# What the slot is to run.
known_to() { # name, program
	if [[ $1 == old* ]]; then
		cp "$2" "$state/bin/$1"
		printf '#!/bin/sh\nunset DIAMONDBACK_ANY_SERVICE DIAMONDBACK_OAUTH\nexec /state/bin/%s\n' "$1" >"$SCRATCH/$1.sh"
		chmod +x "$SCRATCH/$1.sh"
		echo "$SCRATCH/$1.sh"
	else
		echo "$2"
	fi
}

docker rm -f "$C" >/dev/null 2>&1 || true
for x in "${letters[@]}"; do rm -rf "${state:?}/$x"; done
mkdir -p "$state/bin"
first=$(known_to "${programs[0]%%=*}" "${programs[0]#*=}")
settings="DIAMONDBACK_OAUTH=true ${OURS_ENV:-}"
HARNESS=${HARNESS:-$COCOON/conformance} COCOON='' OURS_ENV=$settings SERVER=$first "$here/run.sh" start >"$SCRATCH/start.log" 2>&1 || { tail -n 20 "$SCRATCH/start.log" >&2 && exit 1; }
(cd "$root/conformance" && CGO_ENABLED=0 gently go build -o "$SCRATCH/slot" ./slot)

# The harness's internet gets to know them all.
backends="a.zz=http://127.0.0.1:3000,plc.zz=http://127.0.0.1:2582"
for i in "${!programs[@]}"; do backends+=",${letters[i]}.zz=http://127.0.0.1:$((3001 + i))"; done
inside sh -c 'p=$(cat /state/run/net.pid); kill $p; while kill -0 $p 2>/dev/null; do sleep 0.1; done'
spawn net /state /state/bin/confnet -ca /state/ca.pem -zone zz -backends "$backends"
wait_for http://127.0.0.1:9000/health
for net in $(docker inspect -f '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}' "$C"); do docker network disconnect "$net" "$C"; done
[[ $(inside cat /proc/net/dev | sed -n '3,$s/:.*//p' | tr -d ' ') == lo ]] || die "the container still has a network"

servers=()
if [[ -n ${REFERENCE_TOO:-} ]]; then
	servers+=("reference=http://127.0.0.1:3000=a.zz=$(cat "$state/run/a.pid")")
else
	inside sh -c 'kill $(cat /state/run/a.pid)'
fi
for i in "${!programs[@]}"; do
	x=${letters[i]} name=${programs[i]%%=*} program=${programs[i]#*=} port=$((3001 + i))
	if [[ $i -gt 0 ]]; then
		mkdir -p "$state/$x/data"
		if [[ $name == cocoon* ]]; then
			cp "$program" "$state/bin/server-$x" && own=()
		else
			"$SCRATCH/slot" -pack "$(known_to "$name" "$program")" -o "$state/bin/server-$x"
			read -ra own <<<"DIAMONDBACK_RATE_LIMITS=false DIAMONDBACK_LOOPS=1 $settings"
		fi
		inside "/state/bin/server-$x" create-rotation-key --out "/state/$x/rotation.key" >/dev/null
		inside "/state/bin/server-$x" create-private-jwk --out "/state/$x/jwk.key" >/dev/null
		# The same settings as start_cocoon in pair.sh.
		spawn "$x" "/state/$x" env -i PATH=/bin SSL_CERT_FILE=/state/ca.pem \
			COCOON_ADDR=":$port" COCOON_HOSTNAME="$x.zz" COCOON_DID="did:web:$x.zz" COCOON_ADMIN_PASSWORD=conf-admin \
			COCOON_DB_TYPE=sqlite COCOON_DB_NAME="/state/$x/data/cocoon.db" COCOON_ROTATION_KEY_PATH="/state/$x/rotation.key" COCOON_JWK_PATH="/state/$x/jwk.key" \
			COCOON_SESSION_SECRET=conformance-session-secret-0123456789 COCOON_BLOB_UPLOAD_LIMIT=5242880 \
			COCOON_PLC_URL=https://plc.zz COCOON_CONTACT_EMAIL=contact@conf.zz COCOON_REQUIRE_INVITE=false \
			COCOON_FALLBACK_PROXY=did:web:appview.zz#bsky_appview COCOON_MOD_PROXY=did:web:mod.zz#atproto_labeler \
			COCOON_SMTP_HOST=127.0.0.1 COCOON_SMTP_PORT=1025 COCOON_SMTP_USER=conf COCOON_SMTP_PASS=conf COCOON_SMTP_EMAIL=noreply@conf.zz COCOON_SMTP_NAME=conf \
			COCOON_LOG_LEVEL=info "${own[@]}" "/state/bin/server-$x" run
		wait_for "http://127.0.0.1:$port/xrpc/_health"
	fi
	if [[ $name == cocoon* ]]; then
		servers+=("$name=http://127.0.0.1:$port=$x.zz=$(cat "$state/run/$x.pid")")
		continue
	fi
	# Asked directly, since the slot only passes bytes on.
	read -r pid address < <(sed -n 's/^.* pid \([0-9]*\) on \([0-9.:]*\), published.*/\1 \2/p' "$state/logs/$x.log" | tail -n 1) || die "our server's address isn't in $state/logs/$x.log"
	[[ $(inside sha256sum "/proc/$pid/exe" | cut -d' ' -f1) == "$(sha256sum <"${RUNS:-$program}" | cut -d' ' -f1)" ]] || die "process $pid isn't $program"
	servers+=("$name=http://$address=$x.zz=$pid")
done
rm -f "$state/raw.json"
inside nice -n 19 taskset -c "$DRIVER" /state/bin/perf -core "$CORE" -out /state/raw.json "$@" "${servers[@]}"
[[ ! -e $state/raw.json ]] || cp "$state/raw.json" "$out"
[[ -n ${KEEP:-} ]] || docker rm -f "$C" >/dev/null
