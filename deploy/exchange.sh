# shellcheck shell=bash
# For deploy/quick: puts another build's server into the instance that is open. The tunnel, the name, the secrets, the settings and the accounts stay.
#
# While it happens whoever asks waits, and nobody reaches a server that may have to go again: if it has to, nothing that a visitor was told is lost. First
# cloudflared gets no new connections to its door, so that what is under way can end, and when the server has ended the door is paused. The server before it
# ends with SIGTERM and has to say that it ended well. Then its data are copied, and only then the new one starts on them. If that isn't healthy within a
# minute, the one before comes back, on the copy.
#
# $STATE/update says how far it is, in one line: STAGE FROM TO COPY BUILD. COPY is the volume for the copy, and BUILD the new one's folder. Each stage is
# there before what follows it is done, and all of that can be done twice:
#   begun     the data are as the server before left them, or still has them
#   copied    the copy is whole, and the new server may have written to the data
#   back      the copy is the data from here on
#   good      the new server is healthy: from here on it only goes forward
# Before the first of them $STATE/environment-TAG is there for both servers: what the new one is told, after its program was asked whether it knows all of that, and
# what the old one was told when it was started. If that one has to come back it gets the same again, whatever the settings and these scripts say by now.
# None of it may take longer than five minutes, or it is killed. If this is killed, whatever the moment, the watcher sees that nobody has $STATE/update.lock any more, and has
# `settle` finish it from there. The lock belongs to the processes that were started from here too, so nobody has it only when nothing of a killed one can still
# happen. What such a process hasn't finished after 15 s is killed too.

# short SECONDS COMMAND: for what could hang while visitors wait. (Something in the copy has done that, for two minutes and more, and why isn't known.)
short() { timeout --foreground --signal KILL "$@"; }
# Also for what the functions of common.sh ask Docker.
docker() { short 60 docker "$@"; }

# only_one [WAIT]: takes the lock, for as long as this process and its children live.
only_one() {
	exec 8>"$STATE/update.lock"
	if [[ -n ${1:-} ]]; then flock -w "$1" 8; else flock -n 8; fi || return 1
	# The group is there to be killed, so only one that `timeout` has made for this (deploy/quick) counts, and not that of whoever has started `end`.
	echo "$$ ${in_group:+$(($(ps -o pgid= -p $$)))}" >"$STATE/update.pid"
}
at_work() { [[ $({ tr '\0' ' ' <"/proc/$1/cmdline"; } 2>/dev/null) =~ deploy/quick\ (update|settle|back)\  ]]; }
kill_group() { [[ ! $1 =~ ^[0-9]+$ ]] || kill -KILL -- "-$1" 2>/dev/null || true; }

# stop_update: for an end. Nothing may be started any more after it.
stop_update() {
	local group
	# More than once, as somebody else may get the lock from the one who was killed.
	for _ in 1 2 3 4 5; do
		! only_one || return 0
		read -r _ group <"$STATE/update.pid" || true
		kill_group "$group"
		! only_one 3 || return 0
	done
	log "what an update has started doesn't end, and this goes on without it"
}

# at STAGE: a test has this process killed here, once for each line of its file.
at() {
	[[ -n ${EDGE_STANDIN:-} && $(head -1 "$EDGE_STANDIN/cut" 2>/dev/null) == "$1" ]] || return 0
	sed -i 1d "$EDGE_STANDIN/cut"
	kill -KILL $$
}

# into FILE: what comes in is in FILE, all of it. Or FILE is as it was, and the status says so: on a full disk half a list would be worse than an old one.
into() { cat >"$1.next" && mv "$1.next" "$1" || { rm -f "$1.next"; return 1; }; }
stage() { echo "$1 $from $to $copy $new" | into "$STATE/update"; }

# in_front COMMANDS: the firewall of the network that cloudflared shares with its door.
in_front() { nsenter --preserve-credentials -U -n -t "$(docker inspect -f '{{.State.Pid}}' "$NAME-cloudflared")" nft "add table inet hold; delete table inet hold; $1" || log "no firewall in front of the door"; }
# hold: new connections wait, and what is under way goes on. The kernel tries again each second, for some seconds, and then more and more seldom.
hold() { in_front "add table inet hold; add chain inet hold in { type filter hook input priority -10; }; add rule inet hold in tcp dport 8080 tcp flags & (syn | ack) == syn drop"; }
# shut: all wait, and the new ones are let in at once when it opens. The status says whether the door is really shut. If Docker has refused that, whoever is new still waits, and nobody may go on as if
# visitors couldn't come in. Nobody comes through a door that has ended either.
shut() {
	local status
	docker pause "$NAME-cloudflared-door" >/dev/null 2>&1 || true
	look_at "$NAME-cloudflared-door"
	[[ $status != running && $status != restarting ]] && in_front ""
}
door_is_shut() { local status && look_at "$NAME-cloudflared-door" && [[ $status == paused ]]; }
# unlock: the status says whether it is really open.
unlock() {
	in_front ""
	docker unpause "$NAME-cloudflared-door" >/dev/null 2>&1 || true
	! door_is_shut
}
# The data are in one of these. Another one has them as they were before the update that `back` undoes. And `back --keep` needs one more, to fall back on: if the older
# build isn't well, the way back over the update has to be there still.
volumes=("$NAME-data"{,-2,-3})
# copy_before: the one from before the update, if there is an update that can be undone.
copy_before() { local copy=; [[ ! -e $STATE/updated ]] || read -r _ _ copy _ <"$STATE/updated"; echo "$copy"; }
# is_spare VOLUME: whether it is neither.
is_spare() { [[ $1 != "$(data_volume)" && $1 != "$(copy_before)" ]]; }
# spare: the first of those. Not one that has to stay (`back`): $STATE/kept-VOLUME says why.
spare() {
	local one
	for one in "${volumes[@]}"; do ! is_spare "$one" || [[ -e $STATE/kept-$one ]] || { echo "$one" && return; }; done
}
# drop_spares: what an exchange has left that nobody goes back to.
drop_spares() {
	local one
	for one in "${volumes[@]}"; do
		if ! is_spare "$one"; then
			continue
		elif [[ -e $STATE/kept-$one ]]; then
			log "$one stays: $(cat "$STATE/kept-$one"). When nobody needs it any more: rm $STATE/kept-$one"
		else
			docker volume rm "$one" >/dev/null 2>&1 || true
		fi
	done
}

# to_root [CONTAINER]: sets $root_of, with which nsenter makes a command run as whoever is root in the rootless Docker's user namespace. The volumes' files belong to him. Any container that runs is in it.
to_root() { root_of=(--preserve-credentials -U -t "$(docker inspect -f '{{.State.Pid}}' "${1:-$NAME-relay}")"); }

# repositories: each account's DID and its newest revision, in order. Empty if the server doesn't answer.
repositories() {
	local page cursor=
	while :; do
		page=$(ask GET "http://127.0.0.1:2583/xrpc/com.atproto.sync.listRepos?limit=1000$cursor" 2>/dev/null | tail -1) || return 1
		jq -r '.repos[] | "\(.did) \(.rev)"' <<<"$page" || return 1
		cursor=$(jq -r '.cursor // empty | @uri | "&cursor=" + .' <<<"$page")
		[[ -n $cursor ]] || return 0
	done | LC_ALL=C sort
}

# note_dids: puts into $STATE/dids which DIDs a directory has from here, by what the egress proxy's log says of each request to write one, and those that have an account here, as somebody can
# bring one. A line has a DID and `there`, or `maybe` if nobody has said what became of it. A log goes with its container, so whoever takes that one away calls this first. And the watcher does, once a minute.
# The list only grows. If it can't be read or written the status says so, and it stays as it was: `forget` and the watcher go by it. Nothing here counts on `set -e`, which is off for whoever asks for the status.
note_dids() {
	[[ -e $STATE/plc ]] || return 0
	(
		flock -w 60 7 || exit 1
		old= said= here=
		[[ ! -e $STATE/dids ]] || old=$(cat "$STATE/dids") || exit 1
		if exists "$NAME-egress"; then
			said=$(docker logs "$NAME-egress" 2>&1 | awk '
				$1 == "egress:" && $2 ~ /^did:plc:[a-z2-7]+:$/ {
					did = substr($2, 1, length($2) - 1)
					if ($4 == "is") open[did]++
					else if ($4 == "answers" && $5 ~ /^2/) there[did] = 1
					else if ($4 == "answers" && $5 ~ /^4/ || $4 ~ /^hasn/) open[did]--
				}
				END { for (did in open) if (did in there) print did, "there"; else if (open[did] > 0) print did, "maybe" }') || exit 1
		fi
		here=$(TAG=$(cat "$STATE/tag") repositories | sed -nE 's/^(did:plc:[a-z2-7]+) .*/\1 there/p') || here=
		all=$(printf '%s\n' "$old" "$said" "$here" | LC_ALL=C sort -r | awk 'NF && !seen[$1]++' | LC_ALL=C sort) || exit 1
		[[ -z $all ]] || printf '%s\n' "$all" | into "$STATE/dids"
	) 7>"$STATE/dids.lock"
}
unnoted="nobody can write down which DIDs a directory has from here (is the disk full?)"
# dids: which these are, without a word on each.
dids() { cut -d' ' -f1 "$STATE/dids" 2>/dev/null || true; }
# list_of DIDS: with commas, as whoever gives them up has to name them.
list_of() { paste -sd, <<<"$1"; }
# are_named DIDS LIST: whether LIST has these and no others.
are_named() { [[ $(tr ', ' '\n\n' <<<"$2" | grep . | LC_ALL=C sort -u) == "$(LC_ALL=C sort -u <<<"$1")" ]]; }
# not_named DIDS LIST: those that LIST doesn't have.
not_named() { tr ' ' '\n' <<<"$1" | grep . | grep -vxF -f <(tr ', ' '\n\n' <<<"$2" | grep .) || true; }
# watches PROCESS: whether it is a watcher.
watches() { [[ $({ tr '\0' ' ' <"/proc/$1/cmdline"; } 2>/dev/null) == *"deploy/quick "*watch* ]]; }
# egress_away: the egress proxy goes, but not what its log knows.
egress_away() {
	exists "$NAME-egress" || return 0
	note_dids || { log "$unnoted, so $NAME-egress stays, as only its log knows"; return 1; }
	docker rm -f "$NAME-egress" >/dev/null 2>&1 || true
}
# own_watcher: the one that runs may be from another checkout, and know nothing of updates or of DIDs. One of these scripts takes its place.
own_watcher() {
	local old
	old=$(cat "$STATE/watcher" 2>/dev/null) || old=
	watch_it
	for _ in $(seq 100); do [[ $(cat "$STATE/watcher" 2>/dev/null) == "$old" ]] || break; sleep 0.1; done
	[[ $(cat "$STATE/watcher" 2>/dev/null) != "$old" ]] || die "no new watcher"
	# By now its number can be somebody else's.
	for _ in $(seq 600); do watches "$old" || break; sleep 0.1; done
	! watches "$old" || die "the watcher before, process $old, doesn't end"
}

# settings_for TAG [TAG OF A NEWER BUILD]: finds out what the server of TAG gets here, or says why it can't have the settings, while nothing has been touched.
settings_for() {
	local TAG=$1
	remarks=()
	fit_relay
	server_settings "${@:2}"
	local one
	for one in "${server_environment[@]}"; do [[ $one == -e ]] || echo "$one"; done >"$STATE/environment-$TAG"
}
# settings_of TAG: the same for the one that runs, and is of TAG.
settings_of() { docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$NAME-server" | grep . >"$STATE/environment-$1" || die "nobody can say which settings the server has"; }

# egress_exchange: the egress proxy of $TAG, if what is there is another program, lets out something else, or doesn't do its work.
egress_exchange() {
	[[ $(program "$(image_of egress)") != "$(program "$IMAGES-egress:$TAG")" ]] || ! egress_fits || ! begun "$NAME-egress" || return 0
	egress_away
	egress_run
	log "the egress proxy is that of $TAG"
}
# server_exchange TAG [--without]: this build's server and its egress proxy. With --without it goes on if the proxy doesn't start. That is for the way back: whoever comes is served, and
# commands lead on from there. The other way nobody would be, and the watcher would try the same proxy again and again.
server_exchange() {
	local TAG=$1 one status
	if [[ -z ${2:-} ]]; then
		egress_exchange
	else
		# In a shell of its own, which ends where something fails. Behind an || it wouldn't, and a proxy whose fence doesn't stand could be told to begin.
		set +e
		(set -e && egress_exchange) 2>"$STATE/egress.log"
		status=$?
		set -e
		((!status)) || log "THE EGRESS PROXY OF $TAG DOESN'T START, so the server goes on without one and can ask nobody: $(tail -3 "$STATE/egress.log" | paste -sd' ' | cut -c1-300). deploy/quick mend tries again. If people may sign in by OAuth, or get DIDs, the older proxy may not know what that needs: deploy/quick apps --stop all, deploy/quick plc --stop"
	fi
	if [[ $(image_of server) != "$IMAGES-server:$TAG" ]]; then
		docker rm -f "$NAME-server" >/dev/null 2>&1 || true
		server_mode=("${server_mode_usual[@]}") server_environment=()
		while read -r one; do server_environment+=(-e "$one"); done <"$STATE/environment-$TAG"
		server_run server >/dev/null
	fi
	# Somebody may have ended all of it in the meantime.
	! over || { docker rm -f "$NAME-server" >/dev/null 2>&1 || true; egress_away || docker kill "$NAME-egress" >/dev/null 2>&1 || true; exit 1; }
}
# image_of PART: nothing if it doesn't run.
image_of() { docker inspect -f '{{if .State.Running}}{{.Config.Image}}{{end}}' "$NAME-$1" 2>/dev/null || true; }
# program IMAGE: what an image does. Its layers have the programs, by their content.
program() { [[ -z $1 ]] || docker image inspect -f '{{json .RootFS.Layers}} {{json .Config.Entrypoint}} {{.Config.User}}' "$1" 2>/dev/null || true; }

# program_hash IMAGE: of the program that is really in there, or nothing. The label `program` says it too, but whatever is made from an image gets its labels,
# whichever program it puts there.
program_hash() {
	local made hash
	made=$(docker create "$1" 2>/dev/null) || return 0
	hash=$(docker cp "$made:/diamondback" - 2>/dev/null | tar -xO 2>/dev/null | sha256sum | cut -d' ' -f1) || hash=
	docker rm "$made" >/dev/null 2>&1 || true
	echo "$hash"
}

# healthy TAG [WALLS]: says nothing if it is, within a minute, and else why not. Nobody else can ask it yet. In the file WALLS is what check-walls has said about
# this build before: it may ask for more than an older one has.
healthy() {
	local TAG=$1 end=$((SECONDS + 60)) lost
	until [[ $(ask GET http://127.0.0.1:2583/xrpc/com.atproto.server.describeServer 2>/dev/null | tail -1 | jq -r .did 2>/dev/null) == "did:web:$HOSTNAME_PUBLIC" ]]; do
		running "$NAME-server" || { echo "it ended with $(docker inspect -f '{{.State.ExitCode}}' "$NAME-server"): $(docker logs --tail 1 "$NAME-server" 2>&1 | cut -c1-300)" && return; }
		((SECONDS < end)) || { echo "it didn't answer within a minute: $(docker logs --tail 1 "$NAME-server" 2>&1 | cut -c1-300)" && return; }
		sleep 0.2
	done
	repositories >"$STATE/repositories.now" || { echo "it doesn't say which accounts it has" && return; }
	lost=$(gone "$STATE/repositories.before" "$STATE/repositories.now")
	[[ -z $lost ]] || { echo "accounts are missing, or older than they were: ${lost//$'\n'/ }" | cut -c1-300 && return; }
	[[ $(docker inspect -f '{{.RestartCount}}' "$NAME-server") == 0 ]] || { echo "it ended and was started again" && return; }
	"$here/check-walls" server egress >"$STATE/walls" 2>&1 && return
	lost=$(grep -E '^  WRONG|^check-walls: ' "$STATE/walls" | grep -vxF -f "${2:-/dev/null}" | tr -s ' ' | paste -sd';' | cut -c1-300) || true
	[[ -z $lost ]] || echo "a wall is missing: $lost"
}
# gone BEFORE AFTER: the DIDs that AFTER doesn't have, or has in an older revision. (NR == FNR would take an empty AFTER for the same as BEFORE.)
gone() { LC_ALL=C awk 'FILENAME == ARGV[1] { is[$1] = $2; next } !($1 in is) || (is[$1] "") < ($2 "") { print $1 }' "$2" "$1"; }

# keep_log TAG: a container's log goes with it.
keep_log() { docker logs "$NAME-server" >"$STATE/server-$1-$(date -u +%H%M%S).log" 2>&1 || true; }

# takes_over FOLDER FROM TO [--despite LINES]: whether the build in FOLDER, which is TO, may have the data of FROM and these settings. After load_settings and check_plc.
takes_over() {
	local one
	passed "$1" "${@:4}"
	# deploy/check-upgrade writes this file.
	grep -qxF "$2 -> $3: the newer one takes over the data, with usual and with small limits" "$1/upgrade-from-$2" 2>/dev/null ||
		die "nobody knows whether $3 takes over the data of $2: deploy/check-upgrade $STATE $1"
	check_passing
	[[ ! -e $STATE/is-connected ]] || tried_with_others "$1" "$OAUTH_APPS"
	[[ -z $OAUTH_APPS ]] || tried_with_app "$1"
	[[ $PLC_WRITES == no ]] || tried_with_directory "$1"
	! joins || tried_with_both "$1"
	for one in server egress tools; do docker image inspect "$IMAGES-$one:$3" "$IMAGES-$one:$2" >/dev/null 2>&1 || die "an image of $2 or $3 isn't there any more"; done
}

update() { # the folder of the new build, and: --despite LINES ; --expect FROM_HASH TO_HASH
	local from to new copy began free size status why one headline expect_from= expect_to= despite=()
	[[ -n ${1:-} && -f $1/tag && -d $1/context ]] || die "usage: deploy/quick update FOLDER_OF_THE_NEW_BUILD [--despite LINES] [--expect FROM_HASH TO_HASH]"
	new=$(realpath "$1")
	shift
	while (($#)); do
		case $1 in
		--expect) [[ -n ${2:-} && -n ${3:-} ]] || die "--expect wants the running program's hash and the new one's"; expect_from=$2 expect_to=$3; shift 3 ;;
		*) despite+=("$1"); shift ;;
		esac
	done
	[[ -e $STATE ]] || die "there is no instance"
	only_one || die "an update is under way: deploy/quick state"
	[[ ! -e $STATE/update ]] || die "an update was cut off, and the watcher takes care of it: deploy/quick state"
	! over || die "it is over"
	from=$(cat "$STATE/tag") to=$(cat "$new/tag")
	[[ $to != "$from" ]] || die "it has $to already"
	load_settings
	check_plc
	takes_over "$new" "$from" "$to" "${despite[@]}"
	[[ $(docker inspect -f '{{.State.Status}} {{.Config.Image}}' "$NAME-server" 2>/dev/null) == "running $IMAGES-server:$from" ]] || die "its server doesn't run, so nobody can say what an update breaks: deploy/quick state"
	# Nothing is built here: the image that was checked is the one that comes. With --expect that is certain, by the programs themselves and not by their tags,
	# and so is what runs now.
	if [[ -n $expect_from ]]; then
		one=$(program_hash "$(docker inspect -f '{{.Image}}' "$NAME-server")")
		[[ $one == "$expect_from" ]] || die "the program that runs is ${one:-unknown}, and not $expect_from as expected: nothing is changed"
		one=$(program_hash "$IMAGES-server:$to")
		[[ $one == "$expect_to" ]] || die "the program of $to is ${one:-unknown}, and not $expect_to as expected: nothing is changed"
		say "both programs are as expected: $expect_from runs, and $expect_to comes"
	fi
	to_root
	size=$(data_size) free=$(nsenter "${root_of[@]}" df --output=avail --block-size=1000000 "$(docker volume inspect -f '{{.Mountpoint}}' "$(data_volume)")" | tail -1)
	((free - size > DISK_FLOOR / 1000000 + 10000)) || die "the copy of the data takes $size MB, and there isn't as much on the disk"

	settings_for "$to"
	settings_of "$from"

	headline="update: $from -> $to"
	exchange_core
}

# exchange_core: the machine that both update and keep_back run. The caller has set from, to, new, size and headline, and done
# its own checks. It copies the data as a fallback, runs `to` in place, and goes back to `from` on the fallback if `to` isn't well.
exchange_core() {
	local one place=
	for one in "${volumes[@]}"; do [[ $one == "$(data_volume)" || -e $STATE/kept-$one || -n ${undoes:-} && $one == "$(copy_before)" ]] || place=$one; done
	[[ -n $place ]] || die "there is no place for a copy of the data, as others have to stay: $(cd "$STATE" && ls kept-* | paste -sd' ') in $STATE say why, and whoever takes one of these files away gives up the volume of that name. Nothing is changed"
	log "$headline"
	for one in "${remarks[@]}"; do log "$one"; done
	own_watcher
	"$here/check-walls" server egress >"$STATE/walls.before" 2>&1 || true
	TAG=$from repositories >"$STATE/repositories.before" || die "the server doesn't say which accounts it has"
	# From here on nobody goes back over the update before this one. But if this is the way back itself, that is still wanted if it fails.
	[[ -n ${undoes:-} ]] || rm -f "$STATE/updated"
	drop_spares
	copy=$(spare)

	stage begun
	began=$(uptime_ms)
	hold
	at held
	docker stop --timeout 30 "$NAME-server" >/dev/null 2>&1 || true
	# Whoever came in to the new one before it is found to be well would lose what they wrote, if it isn't.
	if ! shut; then
		go_back "Docker doesn't shut the door, so nothing is changed"
		return 1
	fi
	keep_log "$from"
	status=$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$NAME-server")
	log "$from ended after $(($(uptime_ms) - began)) ms: $status"
	at stopped
	if [[ $status != "exited 0" || $(docker logs --tail 1 "$NAME-server" 2>&1) != *"diamondback: stopped"* ]]; then
		go_back "it didn't end in order, so nothing is changed"
		return 1
	fi
	if ! copy_data; then
		go_back "its data couldn't be copied"
		return 1
	fi
	at copying
	stage copied
	at copied
	# In a shell of its own, which ends if Docker refuses something. The old one gets no such care: if that one can't be started, the watcher tries again.
	set +e
	(set -e && server_exchange "$to") 2>"$STATE/start.log"
	status=$?
	set -e
	! over || exit 1
	if ((status)); then
		go_back "it couldn't be started: $(grep -m 1 -i error "$STATE/start.log" || tail -1 "$STATE/start.log")"
		return 1
	fi
	at started
	why=$(healthy "$to")
	if [[ -n $why ]]; then
		keep_log "$to"
		go_back "$why"
		return 1
	fi
	at healthy
	stage good
	at good
	go_on
}

copy_data() {
	local data there began
	began=$(uptime_ms)
	docker volume create "$copy" >/dev/null || return 1
	data=$(docker volume inspect -f '{{.Mountpoint}}' "$(data_volume)") && there=$(docker volume inspect -f '{{.Mountpoint}}' "$copy") && [[ -n $data && -n $there ]] || return 1
	# Blocks are shared if the file system can do that. Else it has all of them, also those that the store has taken in advance.
	short $((30 + size / 100)) nsenter "${root_of[@]}" cp -a --reflink=auto --sparse=never "$data/." "$there/" || return 1
	[[ $(names_in "$data") == "$(names_in "$there")" ]] || return 1
	log "its data are copied, $size MB in $(($(uptime_ms) - began)) ms, to $copy"
}

names_in() {
	local names
	names=$(short 30 nsenter "${root_of[@]}" find "$1" -printf '%P %y %s %m %U %G\n') && [[ -n $names ]] || { echo "nobody knows: $1" && return; }
	LC_ALL=C short 30 sort <<<"$names"
}

# serves TAG CONTEXT: what the instance says that it has, for all other scripts.
serves() {
	ln -sfn "$2" "$STATE/context.next"
	mv -T "$STATE/context.next" "$STATE/context"
	echo "$1" | into "$STATE/tag"
	echo "$1" | into "$STATE/tag.whole"
}

# go_on: what is left when the new one is healthy.
go_on() {
	if [[ $(readlink "$STATE/context") != "$new/context" ]]; then
		mv "$STATE/repositories.now" "$STATE/repositories.updated" 2>/dev/null || true
		echo "$from $to $copy $(date -u +%FT%T)Z $(readlink "$STATE/context")" | into "$STATE/updated"
	fi
	at going
	serves "$to" "$new/context"
	# After `back --keep` the copy from before the update is one too many.
	drop_spares
	done_with "it has $to now"
}

# go_back WHY: the server before, on data that no other server has touched.
go_back() {
	local now why context one
	read -r now _ <"$STATE/update"
	log "back to $from: $1"
	shut || [[ $now == begun ]] || die "Docker doesn't shut the door. The watcher tries again"
	if [[ $now == copied || $now == back ]]; then
		stage back
		at back
		echo "$copy" | into "$STATE/data"
		renumber
	fi
	server_exchange "$from" --without
	at returned
	why=$(healthy "$from" "$STATE/walls.before")
	# After an update that was good, and is taken back by hand.
	if [[ $(cat "$STATE/tag") != "$from" ]]; then
		read -r _ _ _ _ context <"$STATE/updated"
		serves "$from" "$context"
	fi
	# What was updated is as it was if a `back --keep` has failed. Else it isn't true any more.
	[[ ! -e $STATE/updated ]] || { read -r _ one _ <"$STATE/updated" && [[ $one == "$from" ]]; } || rm -f "$STATE/updated"
	done_with "it has $from again${why:+, AND THAT ONE IS NOT WELL EITHER: $why}"
}

# renumber: for a copy that a server with a backup is to go on with. The backup has what came after that copy, so the server would refuse to start: it would give out the firehose's numbers a second time. With this
# they jump ahead, as after a restore, and others hear of each account again. The program of $to does it, as the older one may not know how. If neither does, all is as it was before there were backups.
renumber() {
	[[ ${#backup_settings[@]} != 0 && $(cat "$STATE/renumbered" 2>/dev/null) != "$copy" && $(image_of server) != "$IMAGES-server:$from" ]] || return 0
	docker stop --timeout 30 "$NAME-server" >/dev/null 2>&1 || true
	local said
	command_mounts=(--mount "type=volume,src=$copy,dst=/data") command_walls=(-rw /data)
	if said=$(TAG=$to program_run renumber --old-has-ended /data 2>&1); then
		log "$(tail -1 <<<"$said" | cut -c1-300)"
		echo "$copy" | into "$STATE/renumbered"
	else
		log "THE COPY COULDN'T BE RENUMBERED, so its server may refuse to go on with the backup: $(tail -1 <<<"$said" | cut -c1-300)"
	fi
	command_mounts=() command_walls=()
}

# done_with TEXT: visitors come in again. As long as they don't it isn't done, and the watcher begins again where it was.
done_with() {
	! over || exit 1
	unlock || { log "THE DOOR IS STILL SHUT, as Docker doesn't open it. The watcher tries again" && exit 1; }
	at open
	log "$1${began:+. Visitors waited for $(($(uptime_ms) - began)) ms}"
	rm -f "$STATE/update" "$STATE/renumbered" "$STATE"/environment-*
}

# reopen WHY: the server that `back` had stopped to see who is in the data comes back as it was, and visitors come in again.
reopen() {
	log "nothing is changed: $1"
	rm -f "$STATE/kept-$(data_volume)"
	[[ $(image_of server) == "$IMAGES-server:$to" ]] || docker start "$NAME-server" >/dev/null 2>&1 || [[ ! -s $STATE/environment-$to ]] || server_exchange "$to" --without
	for _ in $(seq 120); do ! TAG=$to repositories >/dev/null || break; running "$NAME-server" || break; sleep 0.5; done
	done_with "it has $to as before"
}

# close_update: for an instance that is over, and whose end came in the middle of an update. Nothing runs any more, and what $STATE/update says decides which data and which build are the good ones, as in
# go_on and go_back.
close_update() {
	local stage from to copy new context
	[[ -e $STATE/update ]] || return 0
	read -r stage from to copy new <"$STATE/update"
	case $stage in
	good) serves "$to" "$new/context" ;;
	copied | back)
		echo "$copy" | into "$STATE/data"
		# For `start`, once there is a relay again.
		[[ $(cat "$STATE/renumbered" 2>/dev/null) == "$copy" ]] || echo "$copy $to" | into "$STATE/unnumbered"
		[[ $(cat "$STATE/tag") == "$from" ]] || { read -r _ _ _ _ context <"$STATE/updated" && serves "$from" "$context"; }
		rm -f "$STATE/updated"
		;;
	esac
	log "an update was cut off ($stage) when all of it ended. It has $(cat "$STATE/tag") and $(data_volume)"
	rm -f "$STATE/update" "$STATE"/environment-*
}

# settle: for the watcher, after an update that was killed.
settle() {
	local stage from to copy new began= pid group
	if ! only_one; then
		read -r pid group <"$STATE/update.pid" && ! at_work "$pid" || return 0
		# He was killed, and something that he has started isn't done yet.
		only_one 15 || { kill_group "$group" && only_one 3; } || return 0
	fi
	read -r stage from to copy new <"$STATE/update" 2>/dev/null || return 0
	! over || return 0
	load_settings
	check_plc
	log "an update was cut off ($stage). It is finished now"
	if [[ $stage == good ]]; then go_on; elif [[ $stage == closed ]]; then reopen "it was cut off before anything was"; else go_back "It was cut off before the new one was healthy"; fi
}

# older_lets_in FOLDER TAG: whether that older build was tried with an app, if people may sign in to one here, and with a directory, if this one writes to it. Its proxy may not know the rules that it would get, and then
# it doesn't even start. Asked before anything is touched.
older_lets_in() {
	[[ -z $OAUTH_APPS || $(cat "$1/apps" 2>/dev/null) == "$2" ]] ||
		die "people may sign in by OAuth to $(who_gets_in), and nobody has tried $2 with an app. So nothing is changed. The way back is deploy/quick apps --stop all, and then this command again"
	[[ $PLC_WRITES == no || $(cat "$1/writes" 2>/dev/null) == "$2" ]] ||
		die "this server writes to $PLC_URL, and nobody has tried $2 with that. So nothing is changed. The way back is deploy/quick plc --stop, and then this command again"
	! joins || [[ $(cat "$1/joins" 2>/dev/null) == "$2" ]] ||
		die "this server is connected to others, and nobody has tried $2 with that and with a directory at once. So nothing is changed. The way back is deploy/quick connect --stop, and then this command again"
}

# keep_back (deploy/quick back --keep): the older build on the data AS THEY ARE NOW, kept. It says what the older program will
# make of the rows the newer one wrote, then runs it in place. It comes back to the newer one by itself only if the older one doesn't
# start, or isn't well by `healthy`, which reads no account's rows: one that the older program can't read is a 500 later, for that account.
# So deploy/check-back has to have passed for the two. Use this when a new build turned out faulty but has written data that must not be
# lost. `--lose-it` is for the other case, when the data themselves are damaged and the copy from before the update is wanted.
keep_back() {
	local from to new copy began free size status why one older to_now when context headline untested= undoes=1
	[[ ${1:-} != --untested ]] || untested=1
	[[ -e $STATE ]] || die "there is no instance"
	only_one || die "an update is under way: deploy/quick state"
	[[ ! -e $STATE/update ]] || die "an update was cut off, and the watcher takes care of it: deploy/quick state"
	! over || die "it is over"
	[[ -e $STATE/updated ]] || die "no update can be taken back: there was none, or it is taken back already"
	# updated: OLDER NEWER COPY WHEN OLDER-CONTEXT
	read -r older to_now copy when context <"$STATE/updated"
	new=$(dirname "$context")
	[[ -f $new/tag && $(cat "$new/tag") == "$older" && -d $new/context ]] || die "the older build $older isn't there any more; deploy/quick back --lose-it drops the data instead"
	[[ $(cat "$STATE/tag") == "$to_now" ]] || die "it isn't running $to_now any more"
	# Only between two programs that deploy/check-back has tried. It writes a line with the sha256 of both, since the same tag can be another
	# program on another day, and here they are taken from the image that comes and from the one that runs. This guards against a mistake and
	# not against whoever can write into that folder: they could as well say --untested.
	local older_hash newer_hash
	older_hash=$(program_hash "$IMAGES-server:$older")
	newer_hash=$(program_hash "$(docker inspect -f '{{.Image}}' "$NAME-server" 2>/dev/null)")
	if [[ -n $untested ]]; then
		say "WARNING: --untested. Nobody has checked that $older can read the data that $to_now wrote. A row it can't read is a 500 for the account it belongs to; the rest goes on."
	elif [[ -z $older_hash || -z $newer_hash ]]; then
		die "nobody can say which programs are in the images of $older and $to_now, so this can't be checked: only --keep --untested, or deploy/quick back --lose-it"
	elif ! grep -qsE "^$older_hash -> $newer_hash: the older build keeps and reads the newer one's data$" "$new"/keep-from-*; then
		die "nobody has checked that the program of $older ($older_hash) can work with what that of $to_now ($newer_hash) has written. deploy/check-back --from CHECKOUT_OF_$older $new does, and writes it into $new. Or deploy/quick back --lose-it drops what was written since, and --keep --untested goes ahead all the same"
	fi
	load_settings
	check_plc
	older_lets_in "$new" "$older"
	for one in server egress tools; do docker image inspect "$IMAGES-$one:$older" "$IMAGES-$one:$to_now" >/dev/null 2>&1 || die "an image of $older or $to_now isn't there any more"; done
	[[ $(docker inspect -f '{{.State.Status}} {{.Config.Image}}' "$NAME-server" 2>/dev/null) == "running $IMAGES-server:$to_now" ]] || die "its server doesn't run $to_now: deploy/quick state"
	to_root
	size=$(data_size) free=$(nsenter "${root_of[@]}" df --output=avail --block-size=1000000 "$(docker volume inspect -f '{{.Mountpoint}}' "$(data_volume)")" | tail -1)
	((free - size > DISK_FLOOR / 1000000 + 10000)) || die "a copy of the data takes $size MB, and there isn't as much on the disk"
	settings_for "$older" "$to_now"
	settings_of "$to_now"
	say "back to $older, KEEPING all that $to_now has written since $when: records, uploads, passwords, invite codes."
	say "$older reads the newer rows as crates/server/DESIGN.md ('An older program') says: an app password that $to_now made can't sign in and has to be made anew (a session that began with one goes on, after a takedown or a new password for up to two hours); an upload whose record isn't there yet counts for no account's room; a blob that was taken down stays refused, and if its takedown was ended the picture is gone until it is uploaded again; a mail code from before may come once more."
	if TAG=$to_now repositories >"$STATE/repositories.now"; then
		LC_ALL=C awk 'FILENAME == ARGV[1] { was[$1] = $2; next } !($1 in was) { print "  a new account: " $1 } $1 in was && was[$1] != $2 { print "  has written since then: " $1 }' "$STATE/repositories.updated" "$STATE/repositories.now"
	fi
	[[ ! -s $STATE/dids ]] || say "the accounts with a DID of $PLC_URL keep it, and their keys, also those that were made since then. $older $([[ $PLC_WRITES == no ]] && echo "reads that directory and writes nothing there" || echo "goes on writing there for whoever signs up")."
	say "it comes back to $to_now by itself only if $older doesn't start, or isn't well by the health check. A row that $older can't read shows later, as a 500 for the account concerned."
	# exchange_core goes from the running build ($to_now) to the older one, keeping the data: it copies them as a fallback, runs
	# $older in place, and go_back returns to $to_now on the fallback if $older isn't well.
	from=$to_now to=$older
	headline="back, keeping the data: $from -> $to"
	exchange_core
}

# losing SECONDS: sets $known to all DIDs that came since the update, as far as anybody knows, also those that never got an account. And $lost to the DIDs of a directory whose account is in the data as they are, and not in the copy from before the update. $certain if the server has said so. If it hasn't, within
# that time, these are the same.
losing() {
	local end=$((SECONDS + $1))
	certain=
	while :; do
		! TAG=$to repositories >"$STATE/repositories.now" || { certain=1 && break; }
		running "$NAME-server" && ((SECONDS < end)) || break
		sleep 0.5
	done
	lost= known=
	[[ -e $STATE/plc ]] || return 0
	note_dids || die "$unnoted, so nobody can say whose keys would be gone. Nothing is changed"
	known=$(dids | grep -vxF -f <(cut -d' ' -f1 "$STATE/repositories.updated")) || known=
	lost=$known
	[[ -z $certain ]] || lost=$(grep '^did:plc:' "$STATE/repositories.now" | cut -d' ' -f1 | grep -vxF -f <(cut -d' ' -f1 "$STATE/repositories.updated")) || lost=
}

# back [--lose-it [DID,DID..] | --keep [--untested]]: by hand, after an update that was good. --keep is above. The DIDs are those of a directory whose account would be gone. They have to be named, all
# of them, as nobody can take back what the directory says of them. People can sign up while somebody reads that list. So it is made once more when nobody can come in any more, and if it has
# grown the server opens again and nothing is changed.
back() {
	local from to copy when new began one context lost known certain more
	[[ ${1:-} == --keep ]] && { keep_back "${@:2}"; return; }
	[[ -e $STATE ]] || die "there is no instance"
	only_one || die "an update is under way: deploy/quick state"
	[[ ! -e $STATE/update ]] || die "an update was cut off, and the watcher takes care of it: deploy/quick state"
	! over || die "it is over"
	[[ -e $STATE/updated ]] || die "no update can be taken back: there was none, or it is taken back already"
	read -r from to copy when context <"$STATE/updated"
	new=$(dirname "$(readlink "$STATE/context")")
	load_settings
	check_plc
	older_lets_in "$(dirname "$context")" "$from"
	docker volume inspect "$copy" >/dev/null || die "the copy isn't there any more"
	say "back to $from, with the data as they were at $when. ALL THAT WAS WRITTEN SINCE THEN IS LOST: records, uploads, passwords, invite codes. And what somebody has ended since then is good again: sessions, app passwords, an app's access"
	losing 0
	if [[ -n $certain ]]; then
		LC_ALL=C awk 'FILENAME == ARGV[1] { was[$1] = $2; next } !($1 in was) { print "  a new account: " $1 } $1 in was && was[$1] != $2 { print "  has written since then: " $1 }' \
			"$STATE/repositories.updated" "$STATE/repositories.now"
	else
		say "the server doesn't say which accounts have written since then"
	fi
	say "whoever read those on the firehose keeps them, and the events that come next get numbers that others have had. A relay that has read them would be confused"
	if [[ -e $STATE/plc ]]; then
		if [[ -n $lost ]]; then
			say "THESE DIDs LOSE THEIR ACCOUNT, AND THE KEY THAT SIGNS FOR IT, as they came after that:"
			sed 's/^/  /' <<<"$lost"
			say "what $PLC_URL says of them stays for good: that they are here, under the handles that they had. Nobody can sign in to them again, and no command here changes that. Whoever has this server's rotation key can still change or end them by hand. It stays in $NAME-secrets, and a copy was in $(cat "$STATE/plc")"
		fi
		say "an account that was there before and has changed its handle since then has the new one in the directory, and here the old one again. It comes right when its owner sets the handle once more"
	fi
	# All of these have to be named. Whoever names one that came since and never got an account may do so, as the list is longer when the server doesn't answer. Any other name is a mistake.
	if [[ ${1:-} != --lose-it || -n $(not_named "$lost" "${2:-}") || -n $(not_named "$(tr ', ' '\n\n' <<<"${2:-}")" "$known $lost") ]]; then
		[[ ${1:-} != --lose-it || -z ${2:-} ]] || say "those aren't the ones that you have named"
		say "nothing has been done. deploy/quick back --lose-it${lost:+ $(list_of "$lost")} does it" && exit 1
	fi
	settings_for "$from" "$to"
	cp "$STATE/repositories.updated" "$STATE/repositories.before"
	if [[ -e $STATE/plc ]]; then
		# For `reopen`, if the container itself has gone.
		(settings_of "$to") || true
		stage closed
		began=$(uptime_ms)
		hold
		docker stop --timeout 30 "$NAME-server" >/dev/null 2>&1 || true
		shut || { reopen "Docker doesn't shut the door, so people could sign up while this goes on"; exit 1; }
		at closed
		# Alone now, behind a door that is shut.
		docker start "$NAME-server" >/dev/null 2>&1 || true
		losing 60
		at counted
		more=$(not_named "$lost" "${2:-}")
		if [[ -n $more ]]; then
			reopen "somebody has come since the list was made"
			say "these would lose their account and its key too, and nobody has named them:"
			sed 's/^/  /' <<<"$more"
			say "nothing has been done. deploy/quick back --lose-it $(list_of "$lost") does it" && exit 1
		fi
		[[ -n $certain ]] || echo "at $(date -u +%F\ %R) UTC the server didn't say whose accounts are in it, and somebody's keys may be" | into "$STATE/kept-$(data_volume)"
	fi
	for one in "${remarks[@]}"; do log "$one"; done
	stage back
	began=${began:-$(uptime_ms)}
	hold
	docker stop --timeout 30 "$NAME-server" >/dev/null 2>&1 || true
	keep_log "$to"
	go_back "somebody wants it"
}

# again [BUILD [--despite LINES]]: an instance that is over runs once more, with its data, its secrets and its settings, under another name that Cloudflare gives away. Its server is told the name from
# before, and then knows the DIDs that name it as its own. This writes nothing to the directory: docs/PUBLIC.md, section 11, says how the DIDs come after it. BUILD is for one whose program doesn't
# know that setting yet, or for any newer one, with the same conditions as in an update. Its data are copied then, and the copy stays.
# If anything goes wrong the instance is over as before. The same command begins anew, with another name.
again() {
	local usage="usage: deploy/quick again [FOLDER_OF_A_NEWER_BUILD [--despite LINES]]" to new name one place= size free
	# For not_again, which comes when nothing that is local is there any more.
	from= before= copy=
	[[ -e $STATE/name ]] || die "there is no instance: deploy/quick open"
	over || die "it isn't over: deploy/quick state. If a part of it has ended: deploy/quick mend"
	[[ -e $STATE/plc ]] || die "no directory has a DID from here, and a did:web of an address that is gone is gone with it. So another name would bring nobody back: deploy/quick forget, then open"
	only_one || die "somebody is at it already"
	for one in "$NAME-secrets" "$(data_volume)"; do docker volume inspect "$one" >/dev/null 2>&1 || die "$one isn't there any more, and without it nobody's account comes back"; done
	close_update
	from=$(cat "$STATE/tag") to=$from before=$(readlink "$STATE/context") new=
	if (($#)); then
		[[ -f $1/tag && -d $1/context ]] || die "$usage"
		new=$(realpath "$1") to=$(cat "$1/tag")
	fi
	load_settings
	check_plc
	check_passing
	if [[ $to != "$from" ]]; then takes_over "$new" "$from" "$to" "${@:2}"; fi
	TAG=$to
	# Cloudflare is asked for a name only when the server knows what it will be told. It hasn't one yet, so here it hears of another.
	HOSTNAMES_BEFORE=$HOSTNAME_PUBLIC${HOSTNAMES_BEFORE:+,$HOSTNAMES_BEFORE}
	(HOSTNAME_PUBLIC=no-name-yet.trycloudflare.com && server_settings) || die "so the server of $to can't be told where it was before. With a newer build it can: $usage"
	# What runs of it still is from a run of this that was killed.
	"$here/stop" --quiet
	egress_away || die "$unnoted. Nothing is changed"
	if [[ $to != "$from" ]]; then
		for one in "${volumes[@]}"; do [[ $one == "$(data_volume)" || -e $STATE/kept-$one ]] || place=$one; done
		[[ -n $place ]] || die "there is no place for a copy of the data, as others have to stay: $(cd "$STATE" && ls kept-* | paste -sd' ') in $STATE say why, and whoever takes one of these files away gives up the volume of that name. Nothing is changed"
		# Something has to run for `to_root`. This waits for a signal that never comes.
		docker rm -f "$NAME-asked" >/dev/null 2>&1 || true
		docker run --detach --name "$NAME-asked" "${walls[@]}" --network none --memory 64m --pids-limit 32 "$IMAGES-relay:$from" -wait -- /relay >/dev/null
		to_root "$NAME-asked"
		one=$(docker volume inspect -f '{{.Mountpoint}}' "$(data_volume)")
		size=$(nsenter "${root_of[@]}" du -s --block-size=1000000 "$one" | cut -f1) free=$(nsenter "${root_of[@]}" df --output=avail --block-size=1000000 "$one" | tail -1)
		((free - size > DISK_FLOOR / 1000000 + 10000)) || die "the copy of the data takes $size MB, and there isn't as much on the disk. Nothing is changed"
		rm -f "$STATE/updated"
		drop_spares
		copy=$(spare)
		copy_data || die "its data couldn't be copied. Nothing is changed"
		docker rm -f "$NAME-asked" >/dev/null 2>&1 || true
		echo "the data as $from has left them, from before $to ran on them ($(date -u +%F\ %R) UTC)" | into "$STATE/kept-$copy"
		serves "$to" "$new/context"
	fi
	at copied
	trap '[[ $? == 0 ]] || not_again' EXIT
	name=$(quick_tunnel "$STATE/credentials.json")
	HOSTNAME_PUBLIC=$name TUNNEL_ID=$(jq -r .TunnelID "$STATE/credentials.json") TUNNEL_CREDENTIALS=$STATE/credentials.json
	set_for_good again HOSTNAME_PUBLIC HOSTNAMES_BEFORE TUNNEL_ID TUNNEL_CREDENTIALS
	echo "$name" | into "$STATE/name"
	log "$name is ours, and leads nowhere yet. Until now it was ${HOSTNAMES_BEFORE%%,*}"
	# The first account's own name has ended too, and with it a did:web: nobody can write its document any more.
	if [[ -s $STATE/identity ]]; then
		log "$(cat "$STATE/identity") is gone for good, and so is a did:web of that name. Its account stays in the data"
		mv "$STATE/identity" "$STATE/identity.over"
		rm -f "$STATE/identity.url"
	fi
	! exists "$NAME-server" || keep_log "$from"
	at named
	on_air
	log "open again: https://$name, with the data and the keys from before"
	one=$(dids | wc -l)
	[[ $one == 0 ]] || say "$one DIDs of $PLC_URL still say that they are at the old address, until this server is told to change that: docs/PUBLIC.md, section 11, \"The same accounts at another address\", from step 2 on"
	((one <= PLC_WRITES_AN_HOUR)) || say "the egress proxy lets out $PLC_WRITES_AN_HOUR operations in an hour, so that takes at least $(((one - 1) / PLC_WRITES_AN_HOUR)) h. A larger PLC_WRITES_AN_HOUR in $STATE/settings, and then deploy/quick mend, makes it shorter: the server does about 100 in a minute"
}
# not_again: what `again` has started ends, and the instance is over as it was. If a newer build has had the data, the older one gets the copy that no other has touched.
not_again() {
	trap - EXIT
	docker rm -f "$NAME-asked" >/dev/null 2>&1 || true
	end "it didn't start again"
	if [[ -n $copy && $(cat "$STATE/tag") != "$from" ]]; then
		echo "$copy" | into "$STATE/data"
		serves "$from" "$before"
		rm -f "$STATE/kept-$copy"
	fi
	log "it didn't start under another name, and is over as before. The same command tries again"
}
