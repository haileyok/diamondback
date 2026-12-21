#!/bin/bash
# tools/rattle/try.sh PROGRAM: starts the server that Rattle's compiler made and asks it a few things, in a box: no network but its own loopback, nothing of the machine but /usr and /nix to read, a folder of its own to write.
. "$(dirname "$0")/../paths.sh"
B=${1:?PROGRAM}; D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; mkdir -m 700 -p $D/data $D/keys; cp $B $D/server; chmod 755 $D/server
cat > $D/inside.sh <<'I'
export DIAMONDBACK_HOSTNAME=pds.test DIAMONDBACK_DATA=/box/data DIAMONDBACK_PLC_URL=https://plc.invalid DIAMONDBACK_EGRESS=127.0.0.1:9 DIAMONDBACK_LISTEN=127.0.0.1:25831 DIAMONDBACK_LOOPS=2
for one in ADMIN_PASSWORD SESSION_SECRET ROTATION_KEY; do (umask 077; od -An -tx1 -N32 /dev/urandom | tr -d ' \n' > /box/keys/$one); export DIAMONDBACK_${one}_FILE=/box/keys/$one; done
go() { /box/server & P=$!; for i in $(seq 100); do curl -s -o /dev/null http://127.0.0.1:25831/xrpc/_health && break; kill -0 $P 2>/dev/null || break; sleep 0.1; done; }
ask() { printf '%s ' "${@: -1}"; curl -s -m 20 -w ' -> %{http_code} in %{time_total} s\n' "$@" | cut -c1-300; }
go; U=http://127.0.0.1:25831/xrpc
ask $U/_health; ask $U/com.atproto.server.describeServer; ask $U/com.atproto.sync.listRepos; ask $U/com.atproto.server.getSession
code=$(curl -s -u "admin:$(cat /box/keys/ADMIN_PASSWORD)" -H 'content-type: application/json' -d '{"useCount":1}' $U/com.atproto.server.createInviteCode); echo "invite: ${code:0:80}"
ask -H 'content-type: application/json' -d '{"handle":"alice.pds.test","email":"a@example.com","password":"correct horse"}' $U/com.atproto.server.createAccount
echo "kill -9"; kill -9 $P; wait $P 2>/dev/null; go; ask $U/_health
s=$(date +%s%N); kill -TERM $P; wait $P; echo "SIGTERM: exit $? after $((($(date +%s%N)-s)/1000000)) ms"; ls -la /box/data /box/data/store
I
gently bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH "$PATH" --ro-bind /usr /usr --ro-bind-try /nix /nix --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin --ro-bind-try $HOME/.nix-profile $HOME/.nix-profile --dev /dev --proc /proc --tmpfs /tmp --bind $D /box timeout 90 bash /box/inside.sh 2>&1
echo "box: exit $?"
