# Read by the other scripts. Nothing in here opens a port or leaves this machine.
#
#   DIAMONDBACK_STATE  settings, build output and the tag in use (default: below)
#   NAME               first part of all names. A test takes another one than the live server's
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")
# shellcheck disable=SC1091
. "$root/tools/paths.sh"
STATE=${DIAMONDBACK_STATE:-$DIAMONDBACK_WORK/public/live}
NAME=${NAME:-diamondback}
[[ $NAME == diamondback || $NAME == diamondback-* ]] || { echo "NAME has to start with diamondback" >&2; exit 2; }
# A registry that can't exist, so that no push can go anywhere.
IMAGES=diamondback.invalid/diamondback
# The header in which Cloudflare names the visitor.
CLIENT_HEADER=CF-Connecting-IP
export DOCKER_CLI_HINTS=false BUILDX_NO_DEFAULT_ATTESTATIONS=1
# In other languages [a-z] takes letters with accents too.
export LC_ALL=C

say() { echo "== $*"; }
die() { echo "$(basename "$0"): $*" >&2; exit 1; }

# A clock that nobody sets.
uptime_ms() { local up; read -r up _ </proc/uptime; echo "${up/./}0"; }

load_settings() {
	[[ -f $STATE/settings ]] || die "no $STATE/settings: copy $here/settings.example there"
	# shellcheck disable=SC1090,SC1091
	. "$here/settings.example"
	# shellcheck disable=SC1090,SC1091
	. "$STATE/settings"
}

# relay_most: how many connections the relay lets in at once. A clear step above the server's CONNECTIONS, so the
# server decides whose request gives way, not the relay. Without CONNECTIONS (a server that doesn't know it) the old ceiling stays.
relay_most() {
	if [[ -z ${CONNECTIONS:-} ]]; then
		echo 4000
	else
		local margin=$((CONNECTIONS / 4 > 1000 ? CONNECTIONS / 4 : 1000))
		echo $((CONNECTIONS + margin))
	fi
}

# relay_limits MOST: sets $relay_memory, enough for so many connections, each up to 420 KiB of kernel buffers when it's piping, with headroom, and $relay_switches.
# 4,000 is what every relay lets in that isn't told.
MOST_UNTOLD=4000
relay_limits() {
	relay_memory=2g relay_switches=()
	((MOST_UNTOLD == $1)) || relay_switches=(-most "$1")
	if (($1 > 7000)); then relay_memory=$(($1 * 420 / 1024 / 1024 * 3 / 2 + 1))g; elif (($1 > 4000)); then relay_memory=3g; fi
}

# relay_run: the relay, for a server that takes as many connections as the settings say. It has the network that the server joins: loopback and nothing else. --dns: without it the file /etc/resolv.conf would
# name the home's name servers and the tailnet.
relay_run() {
	relay_limits "$(relay_most)"
	docker run --detach --name "$NAME-relay" "${walls[@]}" --network none --hostname diamondback --dns 127.0.0.1 --dns-search . \
		--memory "$relay_memory" --memory-swap "$relay_memory" --cpus 2 --pids-limit 128 --ulimit nofile=65536 \
		--mount "type=volume,src=$NAME-in,dst=/in" --mount "type=volume,src=$NAME-out,dst=/out" --group-add 10013 \
		"$IMAGES-relay:$TAG" \
		-cpus "$CPU_LIST" -filter go -sockets /in -listen 2584 -connect 2583 \
		-- /relay -in /in/http.sock=127.0.0.1:2583 "${relay_switches[@]}" -out 127.0.0.1:2584=/out/egress.sock >/dev/null
	wait_for "$NAME-relay" "relay: ready"
}

# most_of PART: how many connections the relay or the door that runs lets in.
most_of() {
	local words
	words=$(docker inspect -f '{{range .Args}}{{println .}}{{end}}' "$NAME-$1") || die "$NAME-$1 isn't there"
	# What stands before /relay is confine's.
	awk -v most=$MOST_UNTOLD '$0 == "/relay" { its = 1 } its && was == "-most" { most = $0 } { was = $0 } END { print most }' <<<"$words"
}

# fit_relay: an update leaves the relay and the door as they are, so there the server's number goes by theirs. The other way round from relay_most.
fit_relay() {
	local one most least=
	[[ -n ${CONNECTIONS:-} ]] || return 0
	for one in relay cloudflared-door; do
		most=$(most_of "$one")
		[[ -n $least ]] && ((least <= most)) || least=$most
	done
	most=$((least * 4 / 5 < least - 1000 ? least * 4 / 5 : least - 1000))
	((most > 0)) || die "the relay lets in $least connections, and that is too few for any server behind it"
	((CONNECTIONS > most)) || return 0
	remarks+=("the relay and the door stay as they are and let in $least connections, so the server gets DIAMONDBACK_CONNECTIONS=$most, and not $CONNECTIONS")
	CONNECTIONS=$most
}

# What is written to the real PLC directory can never be taken back, so only whoever runs the server decides that. Until
# the settings say so, the server gets no directory that exists: names below .invalid and .test can't. It is told not to
# write either (DIAMONDBACK_PLC_WRITES), and the egress proxy refuses it (egress/main.go). deploy/check-plc tests all three.
# If they do (`deploy/quick plc --write`), the egress proxy lets out reading there, and as writing the one request that is about one DID, PLC_WRITES_AN_HOUR of them in an hour.
# Sets the switches of the egress proxy, and what the server gets to hear about others.
check_plc() {
	check_others
	check_backups
}
check_others() {
	local host=${PLC_URL#https://} real=1
	[[ $PLC_URL != https://* || ! ${host%%/*} =~ ^[a-z0-9.-]+\.(invalid|test)$ ]] || real=
	egress_switches=() server_writes=false server_others=()
	case $CONNECTED in
	no) [[ -z $APPVIEW && -z $CRAWLERS ]] || die "APPVIEW and CRAWLERS are for CONNECTED=yes, and it is no" ;;
	yes)
		# deploy/quick open --connected and deploy/quick connect make that file, and nothing else does. So nobody connects an instance that is there by a line in its settings, or a sandbox.
		[[ -n ${opens_connected:-} || -e $STATE/is-connected ]] || die "CONNECTED is yes, and only deploy/quick open --connected may say so, or deploy/quick connect"
		# One where people get a DID in the directory has what follows, and the others besides. One that was opened connected is for one account, and stricter.
		[[ -e $STATE/plc ]] || { connected && return; }
		;;
	*) die "CONNECTED has to be yes or no" ;;
	esac
	case $PLC_WRITES in
	yes)
		server_writes=true
		if [[ -n $real ]]; then
			[[ $PLC_URL =~ ^https://[a-z0-9-]+(\.[a-z0-9-]+)+$ ]] || die "PLC_URL has to be https:// and the name of a host, and it is $PLC_URL"
			[[ $PLC_WRITES_AN_HOUR =~ ^[1-9][0-9]{0,4}$ ]] || die "PLC_WRITES_AN_HOUR has to be a number from 1 to 99999, and it is $PLC_WRITES_AN_HOUR"
			egress_switches=(-plc-writes)
			# One from before this switch takes only what it knows.
			[[ $PLC_WRITES_AN_HOUR == 20 ]] || egress_switches+=(-writes "$PLC_WRITES_AN_HOUR")
			egress_switches+=(-only "GET,HEAD $PLC_URL/" -only "POST $PLC_URL/did:plc:*")
		fi
		;;
	no)
		if [[ -n $real ]]; then
			# After `deploy/quick plc --stop` the documents of the DIDs that have their account here are still there and nowhere else, so it goes on reading.
			[[ -e $STATE/plc && $PLC_URL =~ ^https://[a-z0-9-]+(\.[a-z0-9-]+)+$ ]] || die "PLC_URL is $PLC_URL, which may be a real directory, and PLC_WRITES is no"
			egress_switches=(-only "GET,HEAD $PLC_URL/")
		fi
		;;
	*) die "PLC_WRITES has to be yes or no" ;;
	esac
	[[ $CONNECTED == no ]] || others_let_out
	# Without a rule everything goes out, for the accounts here have the server look up others: a handle's file, its TXT record, a did:web's document. With OAuth strangers can have it ask as
	# well, so there are rules: these three, and nothing else. A directory has rules too, and then the accounts' questions need theirs.
	if [[ -n $OAUTH_APPS || -n $OAUTH_KEYS ]]; then
		apps_let_out
		# With any app that one is there already.
		[[ $OAUTH_APPS == any ]] || egress_switches+=(-only "GET https://*/")
		egress_switches+=(-only "TXT _atproto.*")
	elif [[ ${#egress_switches[@]} -gt 0 ]]; then
		egress_switches+=(-only "GET https://*/" -only "TXT _atproto.*")
	fi
}

# connected: the same for an instance that was opened with CONNECTED=yes. The server may read the directory, hand requests on to one AppView, and ask relays to come. The egress proxy lets out that, the
# question for the first account's two files, and nothing else at all. Nothing here writes to a directory: PLC_WRITES has to be no, and the proxy has only GET and
# HEAD for it, whatever its name is.
connected() {
	local one name='[a-z0-9-]+(\.[a-z0-9-]+)+'
	[[ $PLC_WRITES == no ]] || die "with CONNECTED=yes PLC_WRITES has to be no: the server never writes to the directory, deploy/first-account --plc does"
	[[ $PLC_URL =~ ^https://$name$ ]] || die "PLC_URL has to be https:// and the name of a host, and it is $PLC_URL"
	# A name that can't exist, as an instance has that isn't connected: this one's account has a did:web, and nothing of it needs the directory. Then that isn't in the list.
	[[ $PLC_URL == *.invalid ]] || egress_switches+=(-only "GET,HEAD $PLC_URL/")
	others_let_out
	apps_let_out
	# An empty list would let out everything.
	[[ ${#egress_switches[@]} -gt 0 ]] || die "with CONNECTED=yes there has to be a directory, an AppView or a relay, and there is none"
	# Only deploy/first-account knows it, and only later.
	if [[ -s $STATE/identity ]]; then
		one=$(cat "$STATE/identity")
		egress_switches+=(-only "GET https://$one/.well-known/did.json" -only "GET https://$one/.well-known/atproto-did" -only "TXT _atproto.$one")
	fi
}

# others_let_out: the AppView and the relays, and that nobody can have them asked who isn't signed in.
others_let_out() {
	# Else it would be CONNECTED=no, and stricter than that in nothing.
	[[ -n $APPVIEW || -n $CRAWLERS || ! -e $STATE/plc ]] || die "CONNECTED is yes, and neither APPVIEW nor CRAWLERS names anybody: deploy/quick connect --stop"
	local one name='[a-z0-9-]+(\.[a-z0-9-]+)+'
	for one in $SERVER_ENV; do
		case $one in
		DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true) ;;
		DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY*) die "with CONNECTED=yes DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY has to be true, and it is ${one#*=}" ;;
		esac
	done
	# Without it anybody could have the server ask the AppView, for any record or handle that isn't here, and the AppView sees this home's address. A server that
	# doesn't know it is refused (only_known_settings).
	server_others+=(-e DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true)
	if [[ -n $APPVIEW ]]; then
		[[ $APPVIEW =~ ^did:web:$name$ ]] || die "APPVIEW has to be did:web: and the name of a host, and it is $APPVIEW"
		egress_switches+=(-only "GET,POST https://${APPVIEW#did:web:}/xrpc/")
		server_others+=(-e "DIAMONDBACK_APPVIEW=$APPVIEW")
	fi
	if [[ -n $CRAWLERS ]]; then
		[[ $CRAWLERS =~ ^https://$name(,https://$name)*$ ]] || die "CRAWLERS has to be https:// and the name of a host, and more of them after commas, and it is $CRAWLERS"
		for one in ${CRAWLERS//,/ }; do egress_switches+=(-only "POST $one/xrpc/com.atproto.sync.requestCrawl"); done
		server_others+=(-e "DIAMONDBACK_CRAWLERS=$CRAWLERS")
	fi
}

# apps_let_out: what OAuth needs, after the rules for the others. An app is known by its client_id, which as a rule is the address of a document that the server asks for. OAUTH_APPS says
# which ones people may sign in to: `any`, as the reference has it, or a list. The addresses above are asked for reasons of our own, and could turn us away if strangers had us ask
# them too. So neither the server nor the proxy asks one of them because of an app.
apps_let_out() {
	local one other name='[a-z0-9-]+(\.[a-z0-9-]+)+'
	[[ -z $OAUTH_KEYS || $OAUTH_APPS == https://* ]] || die "OAUTH_KEYS has the addresses of the keys of apps, and is for a list of apps in OAUTH_APPS"
	[[ -n $OAUTH_APPS ]] || return 0
	if [[ $OAUTH_APPS == any ]]; then
		# Any public host, but none that has a rule, and not this home's own address. And who has a permission set, which apps may name, stands in the DNS.
		egress_switches+=(-only "GET https://*/" -only "TXT _lexicon.*")
		server_others+=(-e DIAMONDBACK_OAUTH=true)
	else
		[[ $CONNECTED == yes ]] || die "OAUTH_APPS is a list of apps, and that is for an instance that is connected. With CONNECTED=no it can only be any, or empty"
		[[ $OAUTH_APPS${OAUTH_KEYS:+,$OAUTH_KEYS} =~ ^https://[^,[:space:]]+(,https://[^,[:space:]]+)*$ ]] ||
			die "OAUTH_APPS has to be any, or addresses that begin with https:// with commas between them, as in OAUTH_KEYS, and they are $OAUTH_APPS and ${OAUTH_KEYS:-nothing}"
		for one in ${OAUTH_APPS//,/ } ${OAUTH_KEYS//,/ }; do
			[[ $one =~ ^https://$name/[A-Za-z0-9._~/-]*[A-Za-z0-9._~-]$ && $one != *..* ]] || die "$one is in OAUTH_APPS or OAUTH_KEYS, and each has to be https://HOST/PATH, whole, in small letters up to the path and without a query"
			for other in "$PLC_URL" "https://${APPVIEW#did:web:}" ${CRAWLERS//,/ } "https://$HOSTNAME_PUBLIC"; do
				[[ $one != "$other"/* ]] || die "$one is in OAUTH_APPS or OAUTH_KEYS, and that host is the directory, the AppView, a relay or this server"
			done
			egress_switches+=(-only "GET $one")
		done
		server_others+=(-e "DIAMONDBACK_OAUTH=${OAUTH_APPS//,/ }")
	fi
	# The server looks at these itself, and unknown_settings hears what it says before anything is touched.
	[[ $OAUTH_REFUSED != *[![:print:]]* ]] || die "OAUTH_REFUSED has to be client_ids with spaces between them"
	[[ -z $OAUTH_REFUSED ]] || server_others+=(-e "DIAMONDBACK_OAUTH_REFUSED=$OAUTH_REFUSED")
}

# check_backups: where the server's backups go (docs/BACKUPS.md): what it hears of that, the folder that it gets, and what the egress proxy lets out. For a bucket at an address, $storage_at is the way through the
# proxy's fence, which otherwise lets nothing go to a private address or to another port than 443.
backup_settings=() backup_mounts=() backup_walls=() storage_at=
check_backups() {
	local scheme host port
	backup_settings=() backup_mounts=() backup_walls=() storage_at=
	[[ -n $BACKUP_BUCKET || -n $BACKUP_FOLDER ]] || return 0
	backup_settings=(-e DIAMONDBACK_BACKUP_KEY_FILE=/secrets/backup-key)
	[[ $BACKUP_PREFIX =~ ^[A-Za-z0-9._/-]*$ ]] || die "BACKUP_PREFIX is made of letters, digits, dots, dashes and slashes, and it is $BACKUP_PREFIX"
	[[ -z $BACKUP_PREFIX ]] || backup_settings+=(-e "DIAMONDBACK_BACKUP_PREFIX=$BACKUP_PREFIX")
	if [[ -n $BACKUP_BUCKET ]]; then
		[[ $BACKUP_BUCKET =~ ^(https?)://([A-Za-z0-9.-]+)(:([1-9][0-9]{0,4}))?(/[A-Za-z0-9._/-]*)?$ ]] || die "BACKUP_BUCKET has to be a URL such as https://s3.example.com/my-bucket, and it is $BACKUP_BUCKET"
		scheme=${BASH_REMATCH[1]} host=${BASH_REMATCH[2]} port=${BASH_REMATCH[4]}
		[[ -n $port ]] || { [[ $scheme == https ]] && port=443 || port=80; }
		if [[ $host =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]]; then
			storage_at="$host . $port"
		elif [[ $scheme != https || $port != 443 ]]; then
			die "BACKUP_BUCKET is without TLS or at another port than 443. The fence lets the proxy go to such a place by its address alone, so the URL needs that in the place of $host"
		fi
		[[ -n $BACKUP_ACCESS_KEY ]] || die "BACKUP_BUCKET wants BACKUP_ACCESS_KEY, the name of the key for it"
		egress_switches+=(-storage "$BACKUP_BUCKET")
		backup_settings+=(-e "DIAMONDBACK_BACKUP_BUCKET=$BACKUP_BUCKET" -e "DIAMONDBACK_BACKUP_REGION=$BACKUP_REGION" -e "DIAMONDBACK_BACKUP_ACCESS_KEY=$BACKUP_ACCESS_KEY" -e DIAMONDBACK_BACKUP_SECRET_KEY_FILE=/secrets/bucket-secret)
	fi
	if [[ -n $BACKUP_FOLDER ]]; then
		[[ $BACKUP_FOLDER == /* && $BACKUP_FOLDER != *[,[:cntrl:]]* ]] || die "BACKUP_FOLDER has to be a whole path, and it is $BACKUP_FOLDER"
		[[ -d $BACKUP_FOLDER ]] || die "there is no folder $BACKUP_FOLDER, where the backups go. Perhaps its disk isn't there"
		backup_settings+=(-e DIAMONDBACK_BACKUP_FOLDER=/backup)
		backup_mounts=(--mount "type=volume,src=$NAME-backup,dst=/backup") backup_walls=(-rw /backup)
	fi
}
# backup_volume: the folder as a volume, since Docker gives an empty one to the user of the image. To remove such a volume removes nothing in the folder.
backup_volume() {
	local where
	[[ ${#backup_mounts[@]} != 0 ]] || return 0
	where=$(docker volume inspect -f '{{index .Options "device"}}' "$NAME-backup" 2>/dev/null) || where=
	[[ $where != "$(realpath "$BACKUP_FOLDER")" ]] || return 0
	docker volume rm "$NAME-backup" >/dev/null 2>&1 || [[ -z $where ]] || die "the volume $NAME-backup is for $where, and something still has it"
	docker volume create --opt type=none --opt o=bind --opt "device=$(realpath "$BACKUP_FOLDER")" "$NAME-backup" >/dev/null
}

# With one of these the server hands requests on to others, and their answers back, or tells others of itself (docs/PUBLIC.md, section 3). For an AppView and for relays
# there are APPVIEW and CRAWLERS, which the egress proxy goes by as well. The other three are for nobody yet. For OAuth there are OAUTH_APPS and OAUTH_REFUSED, so that the
# proxy has the rules that go with it.
check_passing() {
	local one
	for one in $SERVER_ENV; do
		[[ ! $one =~ ^DIAMONDBACK_(APPVIEW|MODERATION|REPORTS|ANY_SERVICE|CRAWLERS|OAUTH) ]] || die "${one%%=*} is in SERVER_ENV. No public server may have it there: docs/PUBLIC.md, section 3, \"What is passed on\""
	done
}

# What all our containers have in common. --ipc none: no /dev/shm. Logs hold 40 MB at most, and go with the container.
# They don't come back by themselves after Docker has restarted.
walls=(
	--cap-drop ALL --security-opt no-new-privileges --read-only --ipc none
	--log-driver json-file --log-opt max-size=10m --log-opt max-file=4
	--ulimit core=0 --pull never
)

# look_at CONTAINER: sets $status, to nothing if there is no such container. If Docker doesn't answer, nobody knows what runs, and that must not
# look like "nothing does": the script ends.
look_at() {
	local said=
	for _ in $(seq 20); do
		# Docker can warn and answer all the same, so the warning is no part of the answer.
		if status=$(docker container inspect -f '{{.State.Status}}' "$1" 2>/dev/null); then
			case $status in created | running | paused | restarting | removing | exited | dead) return ;; esac
			said=$status
			break
		fi
		# The same again for its error. If there is none now, somebody has made the container in between, and the first question is asked again.
		said=$(docker container inspect "$1" 2>&1 >/dev/null) || {
			[[ ${said,,} != *"no such container"* ]] || { status= && return; }
			break
		}
	done
	die "nobody knows whether $1 runs. Docker says: ${said:-one time that there is one, and the next that there is none}"
}
exists() { local status && look_at "$1" && [[ -n $status ]]; }
running() { local status && look_at "$1" && [[ $status == running || $status == restarting || $status == paused ]]; }
# Not one that is made and not started yet.
ended() { local status && look_at "$1" && [[ $status == exited || $status == dead ]]; }

# begun CONTAINER..: whether each of them runs and has its program in it. One that runs may still be waiting for its signal, for good if whoever made it was cut off there:
# then confine is alone. What it starts is its child.
begun() {
	local one pid
	for one; do
		running "$one" && pid=$(docker inspect -f '{{.State.Pid}}' "$one" 2>/dev/null) && [[ -n $(ps -o args= --ppid "$pid" 2>/dev/null | grep -v '^/confine ') ]] || return 1
	done
}

# watcher: sets $pid if the process that watches this instance is there. The number alone could be somebody else's by now.
watcher() {
	pid=$(cat "$STATE/watcher" 2>/dev/null) && [[ $pid =~ ^[0-9]+$ ]] || return 1
	[[ $({ tr '\0' ' ' <"/proc/$pid/cmdline"; } 2>/dev/null) == *"deploy/quick "*watch* ]]
}

# others_know: whether the network has heard of an account of this instance. Only its own server can tell the others when that is over, and under this name. So whatever ends
# here, the rest stays, and somebody has to decide (docs/PUBLIC.md, section 9). Also once the account is deleted: those who weren't there hear of it when they come back.
# And if a directory has DIDs from here (exchange.sh, note_dids): their entries name this address for good.
others_know() { lives_for_others || [[ -e $STATE/is-connected && (-s $STATE/account.gone || -s $STATE/account-plc.gone) || -s $STATE/dids ]]; }
lives_for_others() { [[ -e $STATE/is-connected && (-s $STATE/account || -s $STATE/account-plc) ]]; }

# wait_for CONTAINER TEXT: until its log says so.
wait_for() {
	for _ in $(seq 100); do
		docker logs "$1" 2>&1 | grep -q "$2" && return 0
		running "$1" || break
		sleep 0.1
	done
	# A program that refuses a switch says why, and then lists all that it has.
	{ docker logs "$1" 2>&1 | grep -m 1 '^invalid value' || docker logs "$1" 2>&1 | tail -5; } >&2
	die "$1 didn't start"
}

# data_volume: where the data are. Another one than at first if an update had to be taken back (deploy/exchange.sh).
data_volume() { cat "$STATE/data" 2>/dev/null || echo "$NAME-data"; }

# egress_run: the egress proxy, after check_plc.
#
# If EDGE_STANDIN is set, and has a program `world`, there is no network at all, and that program puts others into the place of the internet there (deploy/check-connected).
# One with CONNECTED=yes never starts without it.
others_stand_in() { [[ -n ${EDGE_STANDIN:-} && ($CONNECTED == yes || -x $EDGE_STANDIN/world) ]]; }
egress_run() {
	local network=(--network "$NAME-egress")
	! others_stand_in ||
		network=(--network none --mount "type=bind,src=$EDGE_STANDIN/ca.pem,dst=/etc/world.pem,readonly" -e SSL_CERT_FILE=/etc/world.pem)
	# It waits for the signal, so it does nothing before its fence stands.
	docker run --detach --name "$NAME-egress" "${walls[@]}" "${network[@]}" --hostname egress \
		--dns 1.1.1.1 --dns 1.0.0.1 --dns-search . \
		--memory 2g --memory-swap 2g --cpus 2 --pids-limit 128 --ulimit nofile=16384 \
		--mount "type=volume,src=$NAME-out,dst=/out" \
		"$IMAGES-egress:$TAG" \
		-wait -cpus "$CPU_LIST" -filter go -sockets /out -ro /etc -connect 443 -connect 53 ${storage_at:+-connect "${storage_at##* }"} \
		-- /egress "${egress_switches[@]}" /out/egress.sock >/dev/null
	fence "$NAME-egress" fence-egress.nft "$storage_at"
	# What stays of it in the background may not keep the locks of whoever starts it (exchange.sh, only_one, and quick, alone).
	! others_stand_in || "$EDGE_STANDIN/world" "$NAME-egress" 8>&- 9>&-
	docker kill --signal USR1 "$NAME-egress" >/dev/null
	wait_for "$NAME-egress" "egress: ready"
}

# egress_fits: whether the proxy that runs lets out what the settings say, after check_plc.
egress_fits() {
	[[ $(docker inspect -f '{{range .Args}}{{println .}}{{end}}' "$NAME-egress" 2>/dev/null | awk 'its && NF; $0 == "/egress" { its = 1 }') == "$(printf '%s\n' "${egress_switches[@]}" /out/egress.sock | grep .)" ]]
}

# The server's arguments, for the server and for deploy/attack, which puts another program in its place.
#   server_arguments IMAGE_KIND [ARGUMENTS OF THE PROGRAM]
server_run() {
	local kind=$1
	shift
	backup_volume
	docker run "${server_mode[@]}" --name "$NAME-server" "${walls[@]}" \
		--network "container:$NAME-relay" --user 10001:10001 \
		--memory "$MEMORY" --memory-swap "$MEMORY" --cpus "$CPUS" --cpu-shares 256 --pids-limit "$PIDS" \
		--ulimit "nofile=$DESCRIPTORS" --ulimit "fsize=$FILE_LIMIT" \
		--mount "type=volume,src=$(data_volume),dst=/data" \
		--mount "type=volume,src=$NAME-secrets,dst=/secrets,readonly" "${backup_mounts[@]}" \
		"${server_environment[@]}" \
		"$IMAGES-$kind:$TAG" \
		-cpus "$CPU_LIST" -filter server -rw /data "${backup_walls[@]}" -ro /secrets -listen 2583 -connect 2584 \
		-watch /data -most "$DATA_LIMIT" -files "$FILES_LIMIT" -floor "$DISK_FLOOR" -floor-files "$DISK_FLOOR_FILES" \
		-- /diamondback "$@"
}

# Five times in the container's whole life, however long it ran in between. After that somebody has to look first why it ends.
server_mode_usual=(--detach --restart on-failure:5)
# Whoever calls server_settings says these aloud.
remarks=()

# server_settings [TAG OF A NEWER BUILD]: sets $server_environment for the server of $TAG. Its image has to be there, and the secrets.
server_settings() {
	server_mode=("${server_mode_usual[@]}")
	server_environment=(
		-e DIAMONDBACK_LISTEN=127.0.0.1:2583 -e DIAMONDBACK_EGRESS=127.0.0.1:2584 -e DIAMONDBACK_DATA=/data
		-e DIAMONDBACK_ROTATION_KEY_FILE=/secrets/rotation-key -e DIAMONDBACK_SESSION_SECRET_FILE=/secrets/session-secret
		-e DIAMONDBACK_ADMIN_PASSWORD_FILE=/secrets/admin-password
		-e "DIAMONDBACK_HOSTNAME=$HOSTNAME_PUBLIC" -e "DIAMONDBACK_PLC_URL=$PLC_URL" -e "DIAMONDBACK_PLC_WRITES=$server_writes"
	)
	# For whoever asks it how long a round through all accounts takes. It goes without if it doesn't know this (only_known_settings).
	[[ $server_writes != true ]] || server_environment+=(-e "DIAMONDBACK_PLC_OPERATIONS_AN_HOUR=$PLC_WRITES_AN_HOUR")
	server_environment+=("${server_others[@]}" "${backup_settings[@]}")
	# deploy/new-rotation-key has put it there.
	[[ -z ${KEYS_BEFORE:-} && ! -e $STATE/keys-before ]] || server_environment+=(-e DIAMONDBACK_ROTATION_KEYS_BEFORE_FILE=/secrets/rotation-keys-before)
	# confine ends the server when only DISK_FLOOR is left. Before that, uploads are refused: with 10 GB to go.
	server_environment+=(-e "DIAMONDBACK_KEEP_FREE=$((DISK_FLOOR + 10000000000))")
	# Nothing refuses anything when DATA_LIMIT comes near. So one account can have a twenty-fifth of it at the most beside its blobs, however that got there. An import may take four times
	# as much for a moment, a sixth of all: the file, the old repository, the new one, and what is sorted. SERVER_ENV may say something else.
	local data=$((DATA_LIMIT / 25))
	((data <= 10000000000)) || data=10000000000
	((data >= 200000000)) || data=200000000
	server_environment+=(-e "DIAMONDBACK_ACCOUNT_DATA=$data")
	# glibc keeps what is freed, and nobody can name a limit. Under many large sign-ins the server held 3.7 GB at most without these two, and 2.3 GB with them; about 1 GB
	# stays even so (docs/PUBLIC.md). An answer takes about a quarter more CPU (conformance/CRASH.md). Rattle's program doesn't look at them, and an image from before
	# them doesn't say who has compiled it.
	if [[ $(docker image inspect -f '{{index .Config.Labels "compiler"}}' "$IMAGES-server:$TAG" 2>/dev/null) == rustc ]]; then
		server_environment+=(-e MALLOC_ARENA_MAX=2 -e MALLOC_MMAP_THRESHOLD_=262144)
	fi
	# The same names that the tunnel leads here, *.example.com there and .example.com for the server. Without them it takes .HOSTNAME.
	[[ -z $HANDLES ]] || server_environment+=(-e "DIAMONDBACK_HANDLE_DOMAINS=${HANDLES#\*}")
	[[ -z $HOSTNAMES_BEFORE ]] || server_environment+=(-e "DIAMONDBACK_HOSTNAMES_BEFORE=$HOSTNAMES_BEFORE")
	[[ -z $CONTACT_EMAIL ]] || server_environment+=(-e "DIAMONDBACK_CONTACT_EMAIL=$CONTACT_EMAIL")
	# How many connections the server holds in all, with the relay a clear step above it (relay_most), so the server, not the relay,
	# decides whose request gives way when it's full. The server refuses to start if 2*CONNECTIONS + 256 > DESCRIPTORS (a connection can
	# need a second descriptor).
	[[ -z $CONNECTIONS ]] || server_environment+=(-e "DIAMONDBACK_CONNECTIONS=$CONNECTIONS")
	local one
	for one in $SERVER_ENV; do server_environment+=(-e "$one"); done
	# Who a visitor is, for the limits: only the tunnel reaches the server, and it sets this header itself. Of two the last one
	# would win, so it comes after the settings.
	server_environment+=(-e "DIAMONDBACK_CLIENT_HEADER=$CLIENT_HEADER")
	only_known_settings "$@"
}

# unknown_settings TAG: prints the names in $server_environment that the server of TAG doesn't know. Only its program can say that, so it is asked, and there is no
# list anywhere that could be wrong or missing in an image. It gets all of them, and one that no program knows and that comes after all others in the alphabet. Then it
# reads them and ends at the first that it doesn't know (crates/diamondback/src/settings.rt, `Rest::end`), before it has looked at any data. It has none here, and no
# network. If it says anything else, such as that a number is too large, it wouldn't start with these settings either.
unknown_settings() {
	local nobodys=DIAMONDBACK_ZZZ_ASKED_ONLY said one given=() unknown=()
	while :; do
		given=()
		for one in "${server_environment[@]}"; do
			[[ $one != -e ]] || continue
			[[ " ${unknown[*]} " == *" ${one%%=*} "* ]] || given+=(-e "$one")
		done
		docker rm -f "$NAME-asked" >/dev/null 2>&1 || true
		docker run --detach --name "$NAME-asked" "${walls[@]}" --network none --user 10001:10001 --memory 256m --memory-swap 256m --cpus 1 --pids-limit 64 \
			--ulimit "nofile=$DESCRIPTORS" --mount "type=volume,src=$NAME-secrets,dst=/secrets,readonly" "${given[@]}" -e "$nobodys=1" \
			"$IMAGES-server:$1" -cpus "$CPU_LIST" -filter server -ro /secrets -- /diamondback >/dev/null || die "nobody can ask the server of $1 which settings it knows"
		timeout --signal KILL 30 docker wait "$NAME-asked" >/dev/null 2>&1 || true
		said=$(docker logs "$NAME-asked" 2>&1 | tail -1)
		docker rm -f "$NAME-asked" >/dev/null 2>&1 || true
		[[ $said =~ ^diamondback:\ there\ is\ no\ setting\ (DIAMONDBACK_[A-Z0-9_]+)$ ]] || die "the server of $1 wouldn't start with these settings. It says: ${said:-nothing}"
		one=${BASH_REMATCH[1]}
		[[ $one != "$nobodys" ]] || break
		[[ " ${unknown[*]} " != *" $one "* ]] || die "the server of $1 still names $one, though it isn't set any more"
		unknown+=("$one")
	done
	[[ ${#unknown[@]} == 0 ]] || printf '%s\n' "${unknown[@]}"
}

# only_known_settings [TAG OF A NEWER BUILD]: a server that is told a setting that it doesn't know ends at once. That is good, as it may be a known one with a mistake
# in it, a limit that would be lost. But then no way back would lead to a build from before a setting. So a server that is older than another one may go without:
# - what the newer one doesn't know either is a mistake, and refused
# - a number is a limit or an amount. The older one never had it, so without it all is as it was with that build, and it is said
# - anything else turns something on or off, or says where something is. Nobody knows what the server does without it, so it is refused
# No value of what is refused is shown: if the name is wrong it can be a secret.
only_known_settings() {
	local unknown newer= name one value kept
	unknown=$(unknown_settings "$TAG") || exit 1
	[[ -n $unknown ]] || return 0
	[[ -z ${1:-} ]] || newer=$(unknown_settings "$1") || exit 1
	for name in $unknown; do
		# This isn't from the settings, and changes nothing that the server does.
		if [[ $name == DIAMONDBACK_PLC_OPERATIONS_AN_HOUR ]]; then
			kept=()
			for one in "${server_environment[@]}"; do [[ $one == -e || $one == "$name="* ]] || kept+=(-e "$one"); done
			server_environment=("${kept[@]}")
			continue
		fi
		[[ -n ${1:-} ]] || die "the server of $TAG knows no setting $name. Is there a mistake in the name?"
		! grep -qxF "$name" <<<"$newer" || die "neither the server of $TAG nor that of $1 knows a setting $name. Is there a mistake in the name?"
		kept=() value=
		for one in "${server_environment[@]}"; do
			[[ $one != -e ]] || continue
			if [[ $one == "$name="* ]]; then value=${one#*=}; else kept+=(-e "$one"); fi
		done
		[[ $value =~ ^[0-9]+$ ]] || die "the server of $TAG doesn't know $name yet. That isn't a number, so it turns something on or off or says where something is, and nobody knows what this server does without it. If it can do without, take it out of the settings first"
		server_environment=("${kept[@]}")
		remarks+=("the server of $TAG doesn't know $name yet and goes without it ($value), as it always did")
		# The relay's ceiling goes by this one.
		[[ $name != DIAMONDBACK_CONNECTIONS ]] || CONNECTIONS=
	done
}

# fence CONTAINER RULES [ADDRESS . PORT]: puts a firewall into a container's own network. The container has no right to change it. With the third one it may go there too, wherever that is.
# As the user who owns the rootless Docker's user namespace, nsenter needs no sudo.
fence() {
	local pid
	pid=$(docker inspect -f '{{.State.Pid}}' "$1")
	[[ $pid -gt 1 ]] || die "$1 has no process"
	nsenter --preserve-credentials -U -n -t "$pid" nft -f "$here/$2" || die "no fence for $1"
	[[ -z ${3:-} ]] || nsenter --preserve-credentials -U -n -t "$pid" nft add element inet fence storage "{ $3 }" || die "no way through the fence of $1 to $3"
	[[ $(nsenter --preserve-credentials -U -n -t "$pid" nft list table inet fence) == *"policy drop"* ]] || die "the fence of $1 isn't there"
}

# program_run [SWITCHES OF DOCKER.. SWITCHES OF confine..] COMMAND..: one of the program's own commands about backups (docs/BACKUPS.md), in the server's place: behind the relay, with its walls, its secrets and its
# settings for them, after check_plc. $command_mounts and $command_walls are for what else it may touch.
command_mounts=() command_walls=()
program_run() {
	local one more=()
	for one in $SERVER_ENV; do [[ $one != DIAMONDBACK_BACKUP_* ]] || more+=(-e "$one"); done
	backup_volume
	docker rm -f "$NAME-command" >/dev/null 2>&1 || true
	docker run --rm --name "$NAME-command" "${walls[@]}" --network "container:$NAME-relay" --user 10001:10001 \
		--memory "$MEMORY" --memory-swap "$MEMORY" --cpus "$CPUS" --pids-limit "$PIDS" --ulimit "nofile=$DESCRIPTORS" --ulimit "fsize=$FILE_LIMIT" \
		--mount "type=volume,src=$NAME-secrets,dst=/secrets,readonly" "${backup_mounts[@]}" "${command_mounts[@]}" \
		-e DIAMONDBACK_EGRESS=127.0.0.1:2584 -e DIAMONDBACK_ROTATION_KEY_FILE=/secrets/rotation-key -e DIAMONDBACK_SESSION_SECRET_FILE=/secrets/session-secret \
		-e DIAMONDBACK_ADMIN_PASSWORD_FILE=/secrets/admin-password "${backup_settings[@]}" "${more[@]}" \
		"$IMAGES-server:$TAG" -cpus "$CPU_LIST" -filter server "${command_walls[@]}" "${backup_walls[@]}" -ro /secrets -connect 2584 -- /diamondback "$@"
}

# backup_state: a line for each backup of the server that runs, by what it says itself, and one more after a restore. The status is 1 if something needs somebody.
backup_state() {
	local said
	said=$(ask -admin /secrets/admin-password GET http://127.0.0.1:2583/operator/backup | tail -1) || { echo "nobody can say how the backups are: the server doesn't answer" && return 1; }
	jq -r '(.backups | if length == 0 then "THERE IS NO BACKUP: docs/BACKUPS.md" else empty end),
		(.backups[] | "backup to \(.to): " + if .state == "well" then "well. All from before \(.safeAt) is safe, \(.secondsAtRisk) s ago"
			else "\(.state | ascii_upcase). " + (if .safeAt then "All from before \(.safeAt) is safe, \(.secondsAtRisk) s ago" else "Nothing is safe yet" end) + (if .why // .trouble then ". " + (.why // .trouble) else "" end) + (if .damages then ". Its own disk no longer gives \(.damaged) of its things, and the backup has them, such as \(.damages[0] | .file // .blob // "account \(.account)"): docs/BACKUPS.md" else "" end) + (if .lacks then ". Its own disk does not give \(.lacking) of its things, and the backup lacks them too, such as \(.lacks[0] | .file // .blob // .checkpoint // "account \(.account)"): docs/BACKUPS.md" else "" end) end),
		(.restored | if . and .accountsLeft > 0 then "restored from a backup: \(.accountsLeft) of \(.accounts) accounts are still to be looked at"
			elif . and (.found | length) > 0 then "restored from a backup: \(.found | length) accounts have left or changed since that moment: deploy/ask --admin GET /operator/backup" else empty end)' <<<"$said" || return 1
	jq -e '.backups | length > 0 and all(.state == "well")' <<<"$said" >/dev/null
}

# ask ARGUMENTS OF tools ask: from this machine to the server, without any port. The server wants to hear from whoever is in
# front of it who asks.
ask() {
	docker run --rm "${walls[@]}" --network "container:$NAME-relay" --user 10001:10001 --memory 128m --pids-limit 64 \
		--mount "type=volume,src=$NAME-secrets,dst=/secrets,readonly" \
		--entrypoint /tools "$IMAGES-tools:$TAG" ask -H "$CLIENT_HEADER: 127.0.0.1" "$@"
}

# put VOLUME FILE: writes what comes in into a volume of cloudflared's, readable by cloudflared only.
put() {
	docker run --rm -i "${walls[@]}" --network none --user 10004:10004 --mount "type=volume,src=$1,dst=/tunnel" \
		--entrypoint /tools "$IMAGES-tools:$TAG" put "/tunnel/$2"
}

# cloudflared VOLUME SWITCHES OF DOCKER.. -- ARGUMENTS..: VOLUME has its files.
cloudflared() {
	local volume=$1 switches=()
	shift
	while [[ $1 != -- ]]; do switches+=("$1") && shift; done
	docker run "${switches[@]}" "${walls[@]}" --user 10004:10012 --memory 3g --memory-swap 3g --cpus 2 --pids-limit 256 --ulimit nofile=65536 \
		--mount "type=volume,src=$volume,dst=/tunnel,readonly" \
		"$IMAGES-tunnel:$TAG" "-wait=${wait_first:-false}" -cpus "$CPU_LIST" -ro /tunnel -ro /etc -listen 20241 -connect 8080 -connect 7844 -connect 53 -- /cloudflared "$@"
}

# tunnel NAME VOLUME SOCKETS CREDENTIALS CONNECTIONS: starts cloudflared in the container NAME, with the configuration that is in VOLUME, and
# NAME-door in the same network, which passes on what comes to 127.0.0.1:8080 to http.sock in SOCKETS (tunnel.yml says why), and lets
# no more than UPLINK bytes a second back out (relay/share.go says why).
#
# If EDGE_STANDIN is set, this opens no tunnel: cloudflared then has no network at all, and deploy/edge takes Cloudflare's place in there.
# The variable names a folder with that program and its certificate; its visitors come to NAME.sock in it (deploy/check-quick).
tunnel() {
	local name=$1 volume=$2 sockets=$3 credentials=$4 connections=$5 network=(--network "$2" --dns 1.1.1.1 --dns 1.0.0.1 --dns-search .) edge=() pid
	put "$volume" credentials.json <"$credentials"
	if [[ -n ${EDGE_STANDIN:-} ]]; then
		put "$volume" edge.pem <"$EDGE_STANDIN/ca.pem"
		network=(--network none --dns 127.0.0.1 --dns-search .) edge=(--edge 127.0.0.1:7844 --cacert /tunnel/edge.pem)
	else
		docker network inspect "$volume" >/dev/null 2>&1 || docker network create "$volume" >/dev/null
	fi
	docker rm -f "$name" "$name-door" >/dev/null 2>&1 || true
	# It waits for the signal, so it does nothing before its fence stands.
	wait_first=true cloudflared "$volume" --detach --name "$name" "${network[@]}" --hostname cloudflared \
		-- tunnel --config /tunnel/config.yml --ha-connections "$connections" "${edge[@]}" run >/dev/null
	fence "$name" fence-tunnel.nft
	pid=$(docker inspect -f '{{.State.Pid}}' "$name")
	if [[ -n ${EDGE_STANDIN:-} ]]; then
		nsenter --preserve-credentials -U -n -t "$pid" "$EDGE_STANDIN/edge" serve "$EDGE_STANDIN" "$credentials" "$EDGE_STANDIN/$name.sock" 200 \
			</dev/null >"$EDGE_STANDIN/$name.log" 2>&1 8>&- 9>&- &
		echo $! >>"$EDGE_STANDIN/pids"
		for _ in $(seq 50); do [[ -S $EDGE_STANDIN/$name.sock ]] && break || sleep 0.1; done
	fi
	# As many as the relay lets in: only `start` knows whether the server has a number of its own.
	relay_limits "$(most_of relay)"
	docker run --detach --name "$name-door" "${walls[@]}" --network "container:$name" \
		--memory "$relay_memory" --memory-swap "$relay_memory" --cpus 2 --pids-limit 128 --ulimit nofile=65536 --mount "type=volume,src=$sockets,dst=/in,readonly" \
		"$IMAGES-relay:$TAG" -cpus "$CPU_LIST" -filter go -listen 8080 -- /relay -rate "$UPLINK" "${relay_switches[@]}" -out 127.0.0.1:8080=/in/http.sock >/dev/null
	wait_for "$name-door" "relay: ready"
	docker kill --signal USR1 "$name" >/dev/null
}

# connections NAME: how many connections with Cloudflare the cloudflared in this container has. Only this machine can ask it.
connections() {
	local pid
	pid=$(docker inspect -f '{{.State.Pid}}' "$1" 2>/dev/null) && [[ $pid -gt 1 ]] || { echo 0 && return; }
	nsenter --preserve-credentials -U -n -t "$pid" curl -s --max-time 5 http://127.0.0.1:20241/ready | jq -r '.readyConnections // 0' 2>/dev/null || echo 0
}

# under_way TUNNEL: how many requests it has now, by cloudflared's own count. Whoever reads the firehose is one for as long as they read. 0 if it doesn't answer: awk says so
# also when it gets nothing.
under_way() {
	local pid
	pid=$(docker inspect -f '{{.State.Pid}}' "$1" 2>/dev/null) && [[ $pid -gt 1 ]] || { echo 0 && return; }
	nsenter --preserve-credentials -U -n -t "$pid" curl -s --max-time 5 http://127.0.0.1:20241/metrics | awk '$1 ~ /^cloudflared_tunnel_concurrent_requests_per_tunnel/ { n += $2 } END { print n + 0 }' || true
}

# data_size: how many MB the server's data take. The volume belongs to a user whom only the rootless Docker's user namespace knows.
data_size() {
	local pid place
	pid=$(docker inspect -f '{{.State.Pid}}' "$NAME-relay") && place=$(docker volume inspect -f '{{.Mountpoint}}' "$(data_volume)") || return 1
	nsenter --preserve-credentials -U -t "$pid" du -s --block-size=1000000 "$place" 2>/dev/null | cut -f1
}

# tunnel_config ID HOSTNAME: tunnel.yml for one tunnel.
tunnel_config() {
	local handles=
	[[ -z ${3:-} ]] || handles="  - hostname: \"$3\"\n    service: http://127.0.0.1:8080"
	sed -e "s|@TUNNEL_ID@|$1|" -e "s|@HOSTNAME@|$2|" -e "s|^@HANDLES@$|$handles|" "$here/tunnel.yml"
}

# instance: for deploy/quick and deploy/first-account. What runs under a name of its own has a folder of its own, in that of the build.
# `quick forget` deletes the folder and all volumes of NAME, so neither may be another one's.
instance() {
	[[ $NAME == diamondback-quick* || $NAME == diamondback-tryquick-* ]] || die "NAME is $NAME, and a quick tunnel's instance has to be diamondback-quick.."
	if [[ -z ${QUICK_BUILD:-} ]]; then
		export QUICK_BUILD=$STATE DIAMONDBACK_STATE=$STATE/$NAME
		STATE=$DIAMONDBACK_STATE
	fi
	[[ $STATE == "$QUICK_BUILD/$NAME" ]] || die "DIAMONDBACK_STATE is $STATE, and not $QUICK_BUILD/$NAME"
}

# quick_tunnel FILE: has Cloudflare make a quick tunnel, writes its credentials to FILE and prints its name. It is the request that cloudflared makes if
# it is started without a tunnel (cmd/cloudflared/tunnel/quick_tunnel.go). Nobody reaches anything before `tunnel` runs it.
quick_tunnel() {
	local answer name
	if [[ -n ${EDGE_STANDIN:-} ]]; then
		answer=$("$EDGE_STANDIN/edge" quick)
	else
		answer=$(curl -sS --fail-with-body --proto =https --max-time 30 --data '' -H 'Content-Type: application/json' https://api.trycloudflare.com/tunnel) ||
			die "Cloudflare gave us no quick tunnel: ${answer:0:300}"
	fi
	name=$(jq -r 'select(.success) | .result.hostname | sub("^https://"; "")' <<<"$answer") || true
	[[ $name =~ ^[a-z0-9-]{1,63}\.trycloudflare\.com$ ]] || die "Cloudflare's answer has no name that we know"
	(umask 077 && jq -e '.result | {AccountTag: .account_tag, TunnelSecret: .secret, TunnelID: .id} | select(all(.[]; type == "string" and . != ""))' <<<"$answer" >"$1") ||
		die "Cloudflare's answer has no credentials"
	echo "$name"
}
